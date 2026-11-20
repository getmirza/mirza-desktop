//! Downloads one model file so that a broken link, a stop or a closed app never costs
//! what already came, and a damaged file never looks like a ready model.
//!
//! The file comes in pieces (HTTP Range) into `<name>.unchecked.part`; when complete it
//! becomes `<name>.unchecked`, its SHA-256 is checked, and only then is it renamed to
//! `<name>`. The same steps, piece size and retry waits as the Android keyboard
//! (`OfflineModel.download`).

use std::fs::{self, File, OpenOptions};
use std::future::Future;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use reqwest::header::{CONTENT_RANGE, RANGE};
use reqwest::StatusCode;
use sha2::{Digest, Sha256};
use tokio::sync::watch;

use crate::errors::Failure;

/// Size of one request; a broken link costs at most this much again.
pub const PIECE_BYTES: u64 = 4 * 1024 * 1024;
/// Failures in a row, with no new byte in between, before the download gives up (the pieces stay).
pub const RETRIES: u32 = 5;

/// The wait before retry number `failures` (1-based): 1, 2, 4, 8, 16 seconds.
pub fn retry_wait(failures: u32) -> Duration {
    Duration::from_millis((1000u64 << failures.saturating_sub(1).min(4)).min(16_000))
}

/// Stops a download from another task. What came stays on disk for the next try.
#[derive(Debug, Clone)]
pub struct Cancel(Arc<watch::Sender<bool>>);

impl Default for Cancel {
    fn default() -> Self {
        Self(Arc::new(watch::channel(false).0))
    }
}

impl Cancel {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.send_replace(true);
    }

    pub fn is_cancelled(&self) -> bool {
        *self.0.borrow()
    }

    /// Returns once [`Cancel::cancel`] was called.
    pub async fn cancelled(&self) {
        let mut receiver = self.0.subscribe();
        // The sender lives in `self`, so the wait cannot end with an error.
        let _ = receiver.wait_for(|cancelled| *cancelled).await;
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadError {
    /// The user stopped it.
    Cancelled,
    /// The server refused with this HTTP status.
    Refused(u16),
    /// The link failed or broke.
    Network { failure: Failure, detail: String },
    /// The connection closed before the piece was whole.
    Incomplete,
    /// The whole file came, with the wrong content.
    Damaged,
    /// The file could not be written.
    Disk(String),
}

impl DownloadError {
    /// Whether asking again can help. A missing file will not appear; a full disk will not empty.
    fn retryable(&self) -> bool {
        match self {
            DownloadError::Refused(status) => *status >= 500,
            DownloadError::Network { .. } | DownloadError::Incomplete => true,
            DownloadError::Cancelled | DownloadError::Damaged | DownloadError::Disk(_) => false,
        }
    }

    /// Stable name for the event log.
    pub fn code(&self) -> &'static str {
        match self {
            DownloadError::Cancelled => "cancelled",
            DownloadError::Refused(status) if (400..500).contains(status) => "not_on_server",
            DownloadError::Refused(_) => "server_down",
            DownloadError::Network { failure, .. } => failure.code(),
            DownloadError::Incomplete => "incomplete",
            DownloadError::Damaged => "damaged",
            DownloadError::Disk(_) => "disk",
        }
    }

    /// Technical detail for the event log.
    pub fn detail(&self) -> String {
        match self {
            DownloadError::Refused(status) => format!("HTTP {status}"),
            DownloadError::Network { detail, .. } | DownloadError::Disk(detail) => detail.clone(),
            other => other.code().to_string(),
        }
    }

    /// The sentence the user reads on the model's row.
    pub fn message_fa(&self) -> String {
        let why = match self {
            DownloadError::Cancelled => return "دانلود متوقف شد.".to_string(),
            // Android: a missing file says so, not "no internet".
            DownloadError::Refused(status) if (400..500).contains(status) => {
                "این فایل الان روی سرور میرزا نیست؛ بعداً دوباره امتحان کنید."
            }
            DownloadError::Refused(_) => Failure::ServerDown.why_fa(),
            DownloadError::Network { failure, .. } => failure.why_fa(),
            DownloadError::Incomplete => Failure::Cut.why_fa(),
            DownloadError::Damaged => "فایل دانلودشده سالم نیست؛ دوباره امتحان کنید.",
            DownloadError::Disk(_) => {
                "فایل روی این دستگاه ذخیره نشد؛ جای خالی دیسک را ببینید و دوباره امتحان کنید."
            }
        };
        format!("دانلود نشد. {why}")
    }
}

fn disk(error: io::Error) -> DownloadError {
    DownloadError::Disk(error.to_string())
}

fn network(error: reqwest::Error) -> DownloadError {
    let failure = if error.is_timeout() {
        Failure::Slow
    } else if error.is_connect() {
        Failure::NoInternet
    } else {
        Failure::Cut
    };
    DownloadError::Network {
        failure,
        detail: error.without_url().to_string(),
    }
}

type Pause = dyn Fn(Duration) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync;

pub struct Downloader {
    client: reqwest::Client,
    /// Where the models are hosted; tests point it at a local server.
    pub models_base_url: String,
    pub piece_bytes: u64,
    /// The wait between retries; tests replace it to count the waits without waiting.
    pub pause: Box<Pause>,
}

/// What one request brought.
struct Piece {
    /// The whole file's size, when the server said it.
    total: Option<u64>,
    /// True when the server sent all of the file, not a piece.
    whole: bool,
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

/// Where the unchecked copy of `dest` waits for its hash check.
pub fn unchecked_path(dest: &Path) -> PathBuf {
    with_suffix(dest, ".unchecked")
}

/// Where the pieces of `dest` are collected.
pub fn part_path(dest: &Path) -> PathBuf {
    with_suffix(dest, ".part")
}

fn length(path: &Path) -> u64 {
    fs::metadata(path)
        .ok()
        .filter(|meta| meta.is_file())
        .map_or(0, |meta| meta.len())
}

/// SHA-256 of a file, as lowercase hex. Reads the whole file: call it off the async threads.
pub fn sha256_file(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1024 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

async fn sha256_matches(path: &Path, sha256: &str) -> Result<bool, DownloadError> {
    let (path, wanted) = (path.to_path_buf(), sha256.to_ascii_lowercase());
    tokio::task::spawn_blocking(move || sha256_file(&path).map(|found| found == wanted))
        .await
        .map_err(|e| DownloadError::Disk(e.to_string()))?
        .map_err(disk)
}

/// True when `path` already holds the right content (size first, then the hash).
pub async fn has_valid_file(path: &Path, bytes: u64, sha256: &str) -> bool {
    length(path) == bytes && sha256_matches(path, sha256).await.unwrap_or(false)
}

impl Downloader {
    pub fn new() -> Result<Self, String> {
        crate::install_tls_provider();
        let client = reqwest::Client::builder()
            .user_agent(crate::config::USER_AGENT)
            .connect_timeout(Duration::from_secs(15))
            // Between two reads, not for the whole file: a big model takes minutes.
            .read_timeout(Duration::from_secs(30))
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self {
            client,
            models_base_url: super::catalog::MODELS_BASE_URL.to_string(),
            piece_bytes: PIECE_BYTES,
            pause: Box::new(|wait| Box::pin(tokio::time::sleep(wait))),
        })
    }

    /// Downloads `url` to `dest` and accepts it only when its SHA-256 is `sha256`. `dest`
    /// only ever exists with the right content: a crash between download and check leaves
    /// an `.unchecked` file, never an unchecked file that looks ready.
    /// `on_progress` gets 0..1, or `None` while the size is unknown.
    pub async fn download_verified(
        &self,
        url: &str,
        dest: &Path,
        sha256: &str,
        cancel: &Cancel,
        on_progress: &mut (dyn FnMut(Option<f32>) + Send),
    ) -> Result<(), DownloadError> {
        let unchecked = unchecked_path(dest);
        self.download(url, &unchecked, cancel, on_progress).await?;
        if !sha256_matches(&unchecked, sha256).await? {
            let _ = fs::remove_file(&unchecked);
            return Err(DownloadError::Damaged);
        }
        // Rename replaces an old file in one step on every system we build for.
        fs::rename(&unchecked, dest).map_err(disk)
    }

    /// Fetches `url` in pieces into `<dest>.part` and renames it to `dest` when complete.
    /// What is in the part file stays when the link breaks, the download is stopped or the
    /// app closes: the next call continues from that byte. A dropped piece is asked for
    /// again, waiting a little longer each time, up to [`RETRIES`] times in a row. A server
    /// that ignores Range sends the whole file, which is then taken from the start.
    pub async fn download(
        &self,
        url: &str,
        dest: &Path,
        cancel: &Cancel,
        on_progress: &mut (dyn FnMut(Option<f32>) + Send),
    ) -> Result<(), DownloadError> {
        let part = part_path(dest);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(disk)?;
        }
        let mut total: Option<u64> = None;
        let mut failures = 0u32;
        loop {
            if cancel.is_cancelled() {
                return Err(DownloadError::Cancelled);
            }
            let have = length(&part);
            if total.is_some_and(|total| total <= have) {
                break;
            }
            let fetched = self
                .fetch_piece(url, &part, have, cancel, &mut |now, piece_total| {
                    let total = piece_total.or(total).filter(|total| *total > 0);
                    on_progress(total.map(|total| (now as f32 / total as f32).min(1.0)));
                })
                .await;
            match fetched {
                Ok(piece) => {
                    if piece.total.is_some() {
                        total = piece.total;
                    }
                    if piece.whole || piece.total.is_none() {
                        break;
                    }
                    failures = 0;
                }
                Err(error) if !error.retryable() => return Err(error),
                Err(error) => {
                    // A piece that brought new bytes is progress: the count starts again.
                    if length(&part) > have {
                        failures = 0;
                    }
                    failures += 1;
                    if failures > RETRIES {
                        return Err(error);
                    }
                    tokio::select! {
                        _ = (self.pause)(retry_wait(failures)) => {}
                        _ = cancel.cancelled() => return Err(DownloadError::Cancelled),
                    }
                }
            }
        }
        if total.is_some_and(|total| total > 0 && length(&part) != total) {
            return Err(DownloadError::Incomplete);
        }
        fs::rename(&part, dest).map_err(disk)
    }

    /// Asks for the bytes from `have` on (at most one piece) and adds them to `part`;
    /// `on_bytes` gets the new length and, when the server said it, the whole file's size.
    async fn fetch_piece(
        &self,
        url: &str,
        part: &Path,
        have: u64,
        cancel: &Cancel,
        on_bytes: &mut (dyn FnMut(u64, Option<u64>) + Send),
    ) -> Result<Piece, DownloadError> {
        let range = format!("bytes={have}-{}", have + self.piece_bytes - 1);
        let request = self.client.get(url).header(RANGE, range).send();
        let mut response = tokio::select! {
            response = request => response.map_err(network)?,
            _ = cancel.cancelled() => return Err(DownloadError::Cancelled),
        };
        let status = response.status();
        // Nothing after the bytes already here: the part file is the whole file (its hash is checked next).
        if status == StatusCode::RANGE_NOT_SATISFIABLE && have > 0 {
            return Ok(Piece {
                total: Some(have),
                whole: true,
            });
        }
        if !status.is_success() {
            return Err(DownloadError::Refused(status.as_u16()));
        }
        let ranged = status == StatusCode::PARTIAL_CONTENT;
        let expected = response.content_length();
        let total = if ranged {
            response
                .headers()
                .get(CONTENT_RANGE)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.rsplit('/').next())
                .and_then(|total| total.trim().parse::<u64>().ok())
        } else {
            expected
        };
        let mut file = if ranged {
            OpenOptions::new().create(true).append(true).open(part)
        } else {
            File::create(part)
        }
        .map_err(disk)?;
        let start = if ranged { have } else { 0 };
        let mut length = start;
        // Before the first byte: a continued download shows at once how much is kept.
        on_bytes(length, total);
        loop {
            let chunk = tokio::select! {
                chunk = response.chunk() => chunk.map_err(network)?,
                _ = cancel.cancelled() => return Err(DownloadError::Cancelled),
            };
            let Some(chunk) = chunk else { break };
            file.write_all(&chunk).map_err(disk)?;
            length += chunk.len() as u64;
            on_bytes(length, total);
        }
        file.flush().map_err(disk)?;
        if expected.is_some_and(|expected| length - start != expected) {
            return Err(DownloadError::Incomplete);
        }
        Ok(Piece {
            total,
            whole: !ranged,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_waits_double_from_one_second_to_sixteen() {
        let waits: Vec<u64> = (1..=RETRIES).map(|n| retry_wait(n).as_secs()).collect();
        assert_eq!(waits, [1, 2, 4, 8, 16]);
        assert_eq!(retry_wait(40).as_secs(), 16);
    }

    #[test]
    fn a_missing_file_says_so_and_not_no_internet() {
        let missing = DownloadError::Refused(404);
        assert!(!missing.retryable());
        assert!(missing.message_fa().contains("میرزا"));
        assert_ne!(
            missing.message_fa(),
            DownloadError::Network {
                failure: Failure::NoInternet,
                detail: String::new()
            }
            .message_fa()
        );
        // A server error may pass; it is asked again.
        assert!(DownloadError::Refused(503).retryable());
        assert_eq!(DownloadError::Refused(503).code(), "server_down");
        assert_eq!(missing.code(), "not_on_server");
    }

    #[test]
    fn the_hash_of_a_file_is_lowercase_hex() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f");
        fs::write(&path, b"abc").unwrap();
        assert_eq!(
            sha256_file(&path).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[tokio::test]
    async fn cancel_is_seen_by_a_waiter_that_started_before_or_after_it() {
        let cancel = Cancel::new();
        assert!(!cancel.is_cancelled());
        let early = tokio::spawn({
            let cancel = cancel.clone();
            async move { cancel.cancelled().await }
        });
        tokio::task::yield_now().await;
        cancel.cancel();
        early.await.unwrap();
        cancel.cancelled().await;
        assert!(cancel.is_cancelled());
    }
}

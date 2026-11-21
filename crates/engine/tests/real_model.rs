//! The whole offline path with the real models: download from the production host
//! with the app's downloader (pieces, SHA-256), load into the engine, and dictate a
//! recording through the app's session code.
//!
//! Ignored by default: it downloads about 90 MB once.
//!
//! cargo test --release -p mirza-desktop-engine --test real_model -- --ignored --nocapture
//!
//! `MIRZA_TEST_MODELS` names the folder that keeps the models between runs (default:
//! `mirza-desktop-test-models` in the system's temporary folder).
//!
//! The recordings are synthetic speech (eSpeak NG 1.52, see `audio/README.md`), which
//! the models hear badly; the test asks only for the words they do get on every system.

use std::collections::VecDeque;
use std::path::PathBuf;

use mirza_desktop_core::offline::catalog::{by_id, ModelSpec};
use mirza_desktop_core::offline::download::{Cancel, Downloader};
use mirza_desktop_core::offline::session::AudioSource;
use mirza_desktop_core::offline::store::ModelStore;
use mirza_desktop_core::session::{SessionEnd, SessionEvent, FRAME_BYTES};
use mirza_desktop_engine::{wav_pcm, Engine};

/// The file as a microphone: 100 ms blocks.
struct Blocks(VecDeque<Vec<u8>>);

impl AudioSource for Blocks {
    fn next_block(&mut self) -> Option<Vec<u8>> {
        self.0.pop_front()
    }
    fn waiting(&self) -> bool {
        false
    }
}

fn store() -> ModelStore {
    let root = std::env::var_os("MIRZA_TEST_MODELS")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("mirza-desktop-test-models"));
    ModelStore::new(root)
}

async fn fetch(store: &ModelStore, model: &'static ModelSpec) {
    let downloader = Downloader::new().expect("http client");
    store
        .download(&downloader, model, &Cancel::new(), &mut |_| {})
        .await
        .unwrap_or_else(|error| {
            panic!(
                "download of {}: {} ({})",
                model.id,
                error.code(),
                error.detail()
            )
        });
    assert!(store.is_ready(model));
    assert_eq!(store.verify(model), Ok(()));
}

/// Dictates `wav` with `model`; returns the text and the number of live updates.
fn dictate(
    engine: &mut Engine,
    store: &ModelStore,
    model: &'static ModelSpec,
    wav: &[u8],
) -> (String, usize) {
    let pcm = wav_pcm(wav).expect("test recording");
    let (loaded, fresh) = engine.prepare(model, &store.dir(model)).expect("load");
    assert!(fresh);
    let blocks = Blocks(pcm.chunks(FRAME_BYTES).map(<[u8]>::to_vec).collect());
    let mut updates = 0;
    let mut opened = false;
    let outcome = loaded.dictate(blocks, |event| match event {
        SessionEvent::Opened => opened = true,
        SessionEvent::Live(_) => updates += 1,
    });
    assert!(opened);
    assert_eq!(outcome.end, SessionEnd::Finished, "{:?}", outcome.detail);
    assert_eq!(outcome.audio_bytes, pcm.len() as u64);
    println!("{}: {updates} live updates: {}", model.id, outcome.text);
    (outcome.text, updates)
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "downloads about 90 MB of models from getmirza.ir"]
async fn the_real_models_download_load_and_dictate() {
    let store = store();
    let persian = by_id("shenava-stream-32m").unwrap();
    let english = by_id("en-conformer-small").unwrap();
    fetch(&store, persian).await;
    fetch(&store, english).await;

    let mut engine = Engine::new();

    // The streaming kind: text while "speaking", then the settled text.
    let (text, updates) = dictate(
        &mut engine,
        &store,
        persian,
        include_bytes!("audio/espeak-fa.wav"),
    );
    assert!(text.contains("سلام"), "{text}");
    assert!(text.split_whitespace().count() >= 3, "{text}");
    assert!(updates >= 3, "{updates}");

    // The whole-phrase kind, in place of the first model: one model in memory at a time.
    let (text, updates) = dictate(
        &mut engine,
        &store,
        english,
        include_bytes!("audio/espeak-en.wav"),
    );
    assert!(text.contains("morning") || text.contains("today"), "{text}");
    assert!(text.split_whitespace().count() >= 3, "{text}");
    assert!(updates >= 1, "{updates}");

    engine.release();
    assert!(!engine.is_loaded());
}

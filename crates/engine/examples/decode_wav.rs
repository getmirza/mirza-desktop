//! Dictates a WAV file with a downloaded model, through the same session code as the
//! app: the audio is handed over in 100 ms blocks as a microphone would, cut at pauses,
//! decoded, and numbers are turned into digits.
//!
//! cargo run --release -p mirza-desktop-engine --example decode_wav -- <model-id> <models-folder> <file.wav>
//!
//! The WAV must be 16 kHz, mono, 16-bit PCM. This is a developer tool: it prints the
//! text, which the app itself never writes anywhere.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::Instant;

use mirza_desktop_core::offline::catalog::by_id;
use mirza_desktop_core::offline::session::AudioSource;
use mirza_desktop_core::offline::store::ModelStore;
use mirza_desktop_core::session::{SessionEvent, FRAME_BYTES};
use mirza_desktop_engine::{wav_pcm, Engine, ENGINE_VERSION};

/// The file as a microphone: 100 ms blocks, none waiting (the model is never "behind").
struct Blocks(VecDeque<Vec<u8>>);

impl AudioSource for Blocks {
    fn next_block(&mut self) -> Option<Vec<u8>> {
        self.0.pop_front()
    }
    fn waiting(&self) -> bool {
        false
    }
}

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [id, root, wav] = arguments.as_slice() else {
        eprintln!("usage: decode_wav <model-id> <models-folder> <file.wav>");
        std::process::exit(2);
    };
    let Some(model) = by_id(id) else {
        eprintln!("unknown model id {id}");
        std::process::exit(2);
    };
    let store = ModelStore::new(PathBuf::from(root));
    if let Err(file) = store.verify(model) {
        eprintln!("{file} of {id} is missing or damaged; run the fetch_model example first");
        std::process::exit(1);
    }
    let pcm = std::fs::read(wav)
        .map_err(|error| error.to_string())
        .and_then(|bytes| wav_pcm(&bytes))
        .unwrap_or_else(|error| {
            eprintln!("{wav}: {error}");
            std::process::exit(1);
        });
    let audio_seconds = pcm.len() as f32 / 32_000.0;

    let mut engine = Engine::new();
    let started = Instant::now();
    let (loaded, _) = engine
        .prepare(model, &store.dir(model))
        .unwrap_or_else(|error| {
            eprintln!("load failed: {error}");
            std::process::exit(1);
        });
    let load_ms = started.elapsed().as_millis();

    let blocks = Blocks(pcm.chunks(FRAME_BYTES).map(<[u8]>::to_vec).collect());
    let started = Instant::now();
    let mut updates = 0;
    let outcome = loaded.dictate(blocks, |event| {
        if let SessionEvent::Live(_) = event {
            updates += 1;
        }
    });
    let decode = started.elapsed().as_secs_f32();

    println!("engine: sherpa-onnx {ENGINE_VERSION}");
    println!(
        "model: {} ({}, {})",
        model.id,
        model.language,
        model.runtime.name()
    );
    println!("audio: {audio_seconds:.2} s");
    println!("load: {load_ms} ms");
    println!(
        "decode: {:.0} ms (real-time factor {:.3})",
        decode * 1000.0,
        decode / audio_seconds.max(0.001)
    );
    println!("live text updates: {updates}");
    println!(
        "end: {}{}",
        outcome.end.name(),
        outcome
            .detail
            .map(|d| format!(" ({d})"))
            .unwrap_or_default()
    );
    println!("text: {}", outcome.text);
}

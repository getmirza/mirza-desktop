//! The speech engine that runs on this machine: sherpa-onnx behind the small traits of
//! `mirza_desktop_core::offline::session`.
//!
//! The calls and numbers are those of the Android keyboard (`SherpaBridge.kt`): 16 kHz,
//! 80 features, 2 threads, CPU, greedy search, no endpointing. A streaming stream is
//! primed with 0.5 s of silence (else the first word can drop) and finished with 2 s of
//! silence and the end mark (so the model's look-ahead reaches the last words).

use std::path::{Path, PathBuf};

use mirza_desktop_core::offline::catalog::{ModelSpec, Runtime, MODEL_ONNX, TOKENS_TXT};
use mirza_desktop_core::offline::session::{
    run_live_session, run_phrase_session, AudioSource, LiveModel, LiveStream, PhraseModel,
};
use mirza_desktop_core::session::{SessionEvent, SessionOutcome};
use sherpa_onnx::{
    OfflineNemoEncDecCtcModelConfig, OfflineRecognizer, OfflineRecognizerConfig, OnlineRecognizer,
    OnlineRecognizerConfig, OnlineStream, OnlineTransducerModelConfig,
};

/// The sherpa-onnx release this crate links.
pub const ENGINE_VERSION: &str = "2.0.1";
const SAMPLE_RATE: i32 = 16_000;
const THREADS: i32 = 2;
const DECODING: &str = "greedy_search";
/// Silence fed before the audio of a streaming phrase: half a second.
const PRIME_SAMPLES: usize = SAMPLE_RATE as usize / 2;
/// Silence fed after it: two seconds.
const TAIL_SAMPLES: usize = SAMPLE_RATE as usize * 2;

fn file(dir: &Path, name: &str) -> Result<Option<String>, String> {
    let path = dir.join(name);
    if !path.is_file() {
        return Err(format!("model file {name} is missing"));
    }
    path.to_str()
        .map(|path| Some(path.to_string()))
        .ok_or_else(|| "the model folder's path is not valid UTF-8".to_string())
}

/// A NeMo CTC model: decodes one whole phrase at a time.
pub struct CtcModel {
    recognizer: OfflineRecognizer,
}

impl CtcModel {
    pub fn load(dir: &Path) -> Result<Self, String> {
        Self::from_files(file(dir, MODEL_ONNX)?, file(dir, TOKENS_TXT)?)
    }

    fn from_files(model: Option<String>, tokens: Option<String>) -> Result<Self, String> {
        let mut config = OfflineRecognizerConfig::default();
        config.feat_config.sample_rate = SAMPLE_RATE;
        config.feat_config.feature_dim = 80;
        config.model_config.nemo_ctc = OfflineNemoEncDecCtcModelConfig { model };
        config.model_config.tokens = tokens;
        config.model_config.num_threads = THREADS;
        config.model_config.debug = false;
        config.model_config.provider = Some("cpu".to_string());
        config.decoding_method = Some(DECODING.to_string());
        OfflineRecognizer::create(&config)
            .map(|recognizer| Self { recognizer })
            .ok_or_else(|| "the engine refused the model".to_string())
    }
}

impl PhraseModel for CtcModel {
    fn decode(&self, samples: &[f32]) -> Result<String, String> {
        let stream = self.recognizer.create_stream();
        stream.accept_waveform(SAMPLE_RATE, samples);
        self.recognizer.decode(&stream);
        stream
            .get_result()
            .map(|result| result.text)
            .ok_or_else(|| "the engine gave no result".to_string())
    }
}

/// A cache-aware streaming transducer: decodes while the user speaks.
pub struct StreamingModel {
    recognizer: OnlineRecognizer,
}

impl StreamingModel {
    pub fn load(dir: &Path) -> Result<Self, String> {
        Self::from_files(
            OnlineTransducerModelConfig {
                encoder: file(dir, "encoder.onnx")?,
                decoder: file(dir, "decoder.onnx")?,
                joiner: file(dir, "joiner.onnx")?,
            },
            file(dir, TOKENS_TXT)?,
        )
    }

    fn from_files(
        transducer: OnlineTransducerModelConfig,
        tokens: Option<String>,
    ) -> Result<Self, String> {
        let mut config = OnlineRecognizerConfig::default();
        config.feat_config.sample_rate = SAMPLE_RATE;
        config.feat_config.feature_dim = 80;
        config.model_config.transducer = transducer;
        config.model_config.tokens = tokens;
        config.model_config.num_threads = THREADS;
        config.model_config.debug = false;
        config.model_config.provider = Some("cpu".to_string());
        config.enable_endpoint = false;
        config.decoding_method = Some(DECODING.to_string());
        OnlineRecognizer::create(&config)
            .map(|recognizer| Self { recognizer })
            .ok_or_else(|| "the engine refused the model".to_string())
    }
}

struct Live<'a> {
    recognizer: &'a OnlineRecognizer,
    stream: OnlineStream,
}

impl Live<'_> {
    fn drain(&self) {
        while self.recognizer.is_ready(&self.stream) {
            self.recognizer.decode(&self.stream);
        }
    }
}

impl LiveModel for StreamingModel {
    fn open_live(&self) -> Result<Box<dyn LiveStream + '_>, String> {
        let stream = self.recognizer.create_stream();
        stream.accept_waveform(SAMPLE_RATE, &vec![0.0; PRIME_SAMPLES]);
        Ok(Box::new(Live {
            recognizer: &self.recognizer,
            stream,
        }))
    }
}

impl LiveStream for Live<'_> {
    fn accept(&mut self, samples: &[f32]) -> Result<(), String> {
        self.stream.accept_waveform(SAMPLE_RATE, samples);
        self.drain();
        Ok(())
    }

    fn text(&mut self) -> Result<String, String> {
        self.recognizer
            .get_result(&self.stream)
            .map(|result| result.text.trim().to_string())
            .ok_or_else(|| "the engine gave no result".to_string())
    }

    fn finish(&mut self) -> Result<String, String> {
        self.stream
            .accept_waveform(SAMPLE_RATE, &vec![0.0; TAIL_SAMPLES]);
        self.stream.input_finished();
        self.drain();
        self.text()
    }
}

/// A model in memory, ready to dictate.
pub enum LoadedModel {
    Phrase(CtcModel),
    Live(StreamingModel),
}

impl LoadedModel {
    /// Loads the files of `spec` from `dir`. Takes a moment and the model's memory.
    ///
    /// The files must be the real ones: sherpa-onnx ends the whole process when it is
    /// given a file that is not a model (seen with a damaged `tokens.txt`). So check the
    /// files against their hashes first (`ModelStore::verify`).
    pub fn load(spec: &ModelSpec, dir: &Path) -> Result<Self, String> {
        match spec.runtime {
            Runtime::NemoCtc => CtcModel::load(dir).map(LoadedModel::Phrase),
            Runtime::StreamingTransducer => StreamingModel::load(dir).map(LoadedModel::Live),
        }
    }

    /// Runs one dictation to its end on the calling thread (see the core's sessions).
    pub fn dictate(
        &self,
        audio: impl AudioSource,
        on_event: impl FnMut(SessionEvent),
    ) -> SessionOutcome {
        match self {
            LoadedModel::Phrase(model) => {
                run_phrase_session(model, audio, std::time::Instant::now, on_event)
            }
            LoadedModel::Live(model) => run_live_session(model, audio, on_event),
        }
    }
}

/// Keeps the model of the last dictation in memory, so the next one starts at once.
/// Another model, or the same one in another folder, is loaded in its place.
#[derive(Default)]
pub struct Engine {
    loaded: Option<(PathBuf, LoadedModel)>,
}

impl Engine {
    pub fn new() -> Self {
        Self::default()
    }

    /// The model of `spec` from `dir`, loaded now unless it already is. The flag says
    /// whether it was loaded by this call.
    pub fn prepare(
        &mut self,
        spec: &ModelSpec,
        dir: &Path,
    ) -> Result<(&LoadedModel, bool), String> {
        let fresh = !self.is_loaded_from(dir);
        if fresh {
            // The old model goes first: two models at once would double the memory.
            self.loaded = None;
            self.loaded = Some((dir.to_path_buf(), LoadedModel::load(spec, dir)?));
        }
        match &self.loaded {
            Some((_, model)) => Ok((model, fresh)),
            None => Err("no model is loaded".to_string()),
        }
    }

    pub fn is_loaded(&self) -> bool {
        self.loaded.is_some()
    }

    /// True when the model in memory came from `dir`.
    pub fn is_loaded_from(&self, dir: &Path) -> bool {
        matches!(&self.loaded, Some((loaded, _)) if loaded == dir)
    }

    /// Frees the model's memory (after the user deletes it).
    pub fn release(&mut self) {
        self.loaded = None;
    }
}

/// The PCM bytes of a WAV file that is 16 kHz, mono, 16-bit: what the sessions take.
/// For the developer tools and tests that dictate from a file.
pub fn wav_pcm(bytes: &[u8]) -> Result<Vec<u8>, String> {
    if bytes.len() < 12 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("not a WAV file".into());
    }
    let u16_at = |at: usize| u16::from_le_bytes([bytes[at], bytes[at + 1]]);
    let u32_at =
        |at: usize| u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
    let mut at = 12;
    let mut format_ok = false;
    while at + 8 <= bytes.len() {
        let size = u32_at(at + 4) as usize;
        let body = at + 8;
        let end = body.saturating_add(size).min(bytes.len());
        match &bytes[at..at + 4] {
            b"fmt " if size >= 16 && end - body >= 16 => {
                // PCM, one channel, 16 kHz, 16 bits.
                let format = (
                    u16_at(body),
                    u16_at(body + 2),
                    u32_at(body + 4),
                    u16_at(body + 14),
                );
                if format != (1, 1, 16_000, 16) {
                    return Err("the WAV must be 16 kHz, mono, 16-bit PCM".into());
                }
                format_ok = true;
            }
            b"data" if format_ok => return Ok(bytes[body..end].to_vec()),
            _ => {}
        }
        at = body.saturating_add(size).saturating_add(size % 2);
    }
    Err("no audio data in the WAV".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mirza_desktop_core::offline::catalog::by_id;

    #[test]
    fn a_missing_model_is_an_error_not_a_crash() {
        let dir = std::env::temp_dir().join("mirza-desktop-engine-no-such-model");
        let mut engine = Engine::new();
        for id in ["shenava-stream-32m", "koochik"] {
            let error = engine.prepare(by_id(id).unwrap(), &dir).err().unwrap();
            assert!(error.contains("missing"), "{error}");
        }
        assert!(!engine.is_loaded());
        engine.release();
    }

    // These call into the engine itself, so they show on every system we build for
    // that it is linked and answers. Decoding speech needs the model files: see
    // `tests/real_model.rs`.
    #[test]
    fn the_engine_answers_and_refuses_files_that_are_not_there() {
        let gone = |name: &str| Some(format!("/no-such-folder/{name}"));
        let ctc = CtcModel::from_files(gone(MODEL_ONNX), gone(TOKENS_TXT));
        assert_eq!(ctc.err().as_deref(), Some("the engine refused the model"));
        let transducer = OnlineTransducerModelConfig {
            encoder: gone("encoder.onnx"),
            decoder: gone("decoder.onnx"),
            joiner: gone("joiner.onnx"),
        };
        let streaming = StreamingModel::from_files(transducer, gone(TOKENS_TXT));
        assert_eq!(
            streaming.err().as_deref(),
            Some("the engine refused the model")
        );
    }

    #[test]
    fn a_wav_gives_its_pcm_and_other_formats_are_refused() {
        let wav = |channels: u16, rate: u32, extra: &[u8]| {
            let mut bytes = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0".to_vec();
            bytes.extend_from_slice(&channels.to_le_bytes());
            bytes.extend_from_slice(&rate.to_le_bytes());
            bytes.extend_from_slice(&[0, 0, 0, 0, 2, 0, 16, 0]);
            bytes.extend_from_slice(extra);
            bytes.extend_from_slice(b"data\x04\0\0\0\x01\x02\x03\x04");
            bytes
        };
        assert_eq!(wav_pcm(&wav(1, 16_000, b"")).unwrap(), [1, 2, 3, 4]);
        // A chunk of odd length before the data, as some writers add.
        assert_eq!(
            wav_pcm(&wav(1, 16_000, b"LIST\x03\0\0\0abc\0")).unwrap(),
            [1, 2, 3, 4]
        );
        assert!(wav_pcm(&wav(2, 16_000, b"")).is_err());
        assert!(wav_pcm(&wav(1, 44_100, b"")).is_err());
        assert!(wav_pcm(b"not a wav").is_err());
        assert!(wav_pcm(b"RIFF\0\0\0\0WAVEfmt ").is_err());
    }
}

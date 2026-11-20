//! The speech models the app can download and run on this machine.
//!
//! The same catalog as the Android keyboard (`OfflineModel.kt`): the same files at the
//! same addresses with the same SHA-256, three levels per language, one in use per
//! language. The user sees a level (light, balanced, accurate), never a model name.

pub const MODEL_ONNX: &str = "model.onnx";
pub const TOKENS_TXT: &str = "tokens.txt";
/// Where the model files are hosted: `<MODELS_BASE_URL>/<host_dir>/<file>`.
pub const MODELS_BASE_URL: &str = "https://getmirza.ir/app/engine/models";

/// How the engine runs a model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Runtime {
    /// NeMo CTC: decodes a whole phrase at a time.
    NemoCtc,
    /// Cache-aware streaming transducer: decodes while the user speaks.
    StreamingTransducer,
}

impl Runtime {
    pub fn required_files(self) -> &'static [&'static str] {
        match self {
            Runtime::NemoCtc => &[MODEL_ONNX, TOKENS_TXT],
            Runtime::StreamingTransducer => {
                &["encoder.onnx", "decoder.onnx", "joiner.onnx", TOKENS_TXT]
            }
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Runtime::NemoCtc => "nemo_ctc",
            Runtime::StreamingTransducer => "streaming_transducer",
        }
    }
}

/// One file of a model: the app refuses it unless its SHA-256 matches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelFile {
    pub name: &'static str,
    pub bytes: u64,
    pub sha256: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelSpec {
    pub id: &'static str,
    /// ISO 639-1 code of the spoken language.
    pub language: &'static str,
    pub runtime: Runtime,
    /// The level's name for the user.
    pub label_fa: &'static str,
    /// What the level gives, in everyday words.
    pub note_fa: &'static str,
    /// Folder under the app's models directory.
    pub dir: &'static str,
    /// Folder on the server.
    pub host_dir: &'static str,
    /// In download order: small files first.
    pub files: &'static [ModelFile],
    /// Peak memory of a process that loads it and decodes 30 s (measured for the Android
    /// keyboard, 2 threads); decides which machines can carry it, see [`fits`].
    pub peak_ram_mb: u64,
    pub license: &'static str,
}

impl ModelSpec {
    pub fn download_bytes(&self) -> u64 {
        self.files.iter().map(|file| file.bytes).sum()
    }

    /// The address of `file` at the production host.
    pub fn url(&self, file: &ModelFile) -> String {
        self.url_at(MODELS_BASE_URL, file)
    }

    pub fn url_at(&self, base_url: &str, file: &ModelFile) -> String {
        format!("{base_url}/{}/{}", self.host_dir, file.name)
    }

    pub fn is_live(&self) -> bool {
        self.runtime == Runtime::StreamingTransducer
    }
}

const TOKENS_FA_SHA: &str = "8e192963f6e666dfa5721e5cbd4710bc1ef592460a45f08cefc94b2db16a6954";
const TOKENS_EN_SHA: &str = "1adce7866285e6a4aac6208b120d5b8e4302b7cae5f2ae541c343097773fd988";

const LIGHT: (&str, &str) = ("سبک", "سریع‌ترین و کم‌حجم‌ترین");
const BALANCED: (&str, &str) = ("متعادل", "دقیق‌تر");
const ACCURATE: (&str, &str) = ("دقیق", "بیشترین دقت، برای دستگاه‌های قوی");

/// Every model, per language from light to accurate.
pub const ALL: &[ModelSpec] = &[
    ModelSpec {
        id: "shenava-stream-32m",
        language: "fa",
        runtime: Runtime::StreamingTransducer,
        label_fa: LIGHT.0,
        note_fa: LIGHT.1,
        dir: "shenava-stream-32m",
        host_dir: "shenava-stream-32m",
        files: &[
            ModelFile {
                name: TOKENS_TXT,
                bytes: 11_862,
                sha256: "9fdf2c0e7a00b1d6ce223a32a6e5e62a60a08767058d26c5f96021cd000ddda8",
            },
            ModelFile {
                name: "joiner.onnx",
                bytes: 1_244_340,
                sha256: "46d022b51097927c2902e56d34caeb0d120c1f1f9e93b205d73b460375642eb5",
            },
            ModelFile {
                name: "decoder.onnx",
                bytes: 3_955_864,
                sha256: "d2f780c0653d79db1e4d1289244db439f5f09cd8a7f3afc956ee6234abaeb890",
            },
            ModelFile {
                name: "encoder.onnx",
                bytes: 38_057_685,
                sha256: "6ee1adc6df4c8eb47cba5d767e1867516f34bb7565fc11c62e0bccbf26ca9687",
            },
        ],
        peak_ram_mb: 154,
        license: "Apache-2.0",
    },
    ModelSpec {
        id: "koochik",
        language: "fa",
        runtime: Runtime::NemoCtc,
        label_fa: BALANCED.0,
        note_fa: BALANCED.1,
        dir: "shenava-koochik-int8",
        host_dir: "koochik-int8",
        files: &[
            ModelFile {
                name: TOKENS_TXT,
                bytes: 12_236,
                sha256: TOKENS_FA_SHA,
            },
            ModelFile {
                name: MODEL_ONNX,
                bytes: 131_954_106,
                sha256: "0eee62598091b73d93a3004866516e7a2d94bc0919b2f4c755d67cb1b82ae06e",
            },
        ],
        peak_ram_mb: 460,
        license: "Apache-2.0",
    },
    ModelSpec {
        id: "koochik-plus",
        language: "fa",
        runtime: Runtime::NemoCtc,
        label_fa: ACCURATE.0,
        note_fa: ACCURATE.1,
        dir: "shenava-koochik-plus-int8",
        host_dir: "koochik-plus-int8",
        files: &[
            ModelFile {
                name: TOKENS_TXT,
                bytes: 12_236,
                sha256: TOKENS_FA_SHA,
            },
            ModelFile {
                name: MODEL_ONNX,
                bytes: 174_839_480,
                sha256: "2c7614230f84194548dcd762b08a213ed09a10f9346cbecdcc0b72b92af61cf9",
            },
        ],
        peak_ram_mb: 601,
        license: "Apache-2.0",
    },
    ModelSpec {
        id: "en-conformer-small",
        language: "en",
        runtime: Runtime::NemoCtc,
        label_fa: LIGHT.0,
        note_fa: LIGHT.1,
        dir: "en-conformer-small-int8",
        host_dir: "en-conformer-small-int8",
        files: &[
            ModelFile {
                name: TOKENS_TXT,
                bytes: 11_611,
                sha256: TOKENS_EN_SHA,
            },
            ModelFile {
                name: MODEL_ONNX,
                bytes: 46_419_854,
                sha256: "66cfde4ce0b6da9e1a4352e58f0c968f87da23070cf229c81ae0d520cddad2a2",
            },
        ],
        peak_ram_mb: 220,
        license: "CC-BY-4.0",
    },
    ModelSpec {
        id: "en-conformer-medium",
        language: "en",
        runtime: Runtime::NemoCtc,
        label_fa: BALANCED.0,
        note_fa: BALANCED.1,
        dir: "en-conformer-medium-int8",
        host_dir: "en-conformer-medium-int8",
        files: &[
            ModelFile {
                name: TOKENS_TXT,
                bytes: 11_611,
                sha256: TOKENS_EN_SHA,
            },
            ModelFile {
                name: MODEL_ONNX,
                bytes: 67_632_742,
                sha256: "c6a9ebcdd25bd7a4609ab64e694ce91b7e2503f4a8c77df6daca405b2734df6a",
            },
        ],
        peak_ram_mb: 291,
        license: "NGC terms of use",
    },
    ModelSpec {
        id: "en-fastconformer-large",
        language: "en",
        runtime: Runtime::NemoCtc,
        label_fa: ACCURATE.0,
        note_fa: ACCURATE.1,
        dir: "en-fastconformer-large-int8",
        host_dir: "en-fastconformer-large-int8",
        files: &[
            ModelFile {
                name: TOKENS_TXT,
                bytes: 11_433,
                sha256: "89c165b98df7af718ec0e872177279bfad4ade51331f1be92753c9583a1ef30d",
            },
            ModelFile {
                name: MODEL_ONNX,
                bytes: 131_652_491,
                sha256: "4cfe030e52d0c7022c9c92856ab34139469adc9ab1349ef496fd3e0f95ed7199",
            },
        ],
        peak_ram_mb: 444,
        license: "CC-BY-4.0",
    },
];

/// Spoken languages with a model, in catalog order.
pub const LANGUAGES: &[&str] = &["fa", "en"];
/// The language of a new user: the app itself is Persian.
pub const DEFAULT_LANGUAGE: &str = "fa";

/// A language's name in its own script.
pub fn language_name(code: &str) -> &'static str {
    match code {
        "fa" => "فارسی",
        "en" => "English",
        _ => "",
    }
}

/// The models of `language`, light to accurate.
pub fn for_language(language: &str) -> impl Iterator<Item = &'static ModelSpec> + '_ {
    ALL.iter().filter(move |model| model.language == language)
}

pub fn by_id(id: &str) -> Option<&'static ModelSpec> {
    ALL.iter().find(|model| model.id == id)
}

fn default_id(language: &str) -> &'static str {
    match language {
        "en" => "en-conformer-small",
        _ => "shenava-stream-32m",
    }
}

/// The language offline dictation uses: the saved one when there is a model for it.
pub fn pick_language(saved: Option<&str>) -> &'static str {
    saved
        .and_then(|saved| LANGUAGES.iter().find(|code| **code == saved))
        .copied()
        .unwrap_or(DEFAULT_LANGUAGE)
}

/// The model of `language`: the saved choice when it is a model of that language, else
/// the light one (small download, runs on every machine).
pub fn resolve(language: &str, saved: Option<&str>) -> &'static ModelSpec {
    saved
        .and_then(by_id)
        .filter(|model| model.language == language)
        .or_else(|| by_id(default_id(language)).filter(|model| model.language == language))
        .or_else(|| for_language(language).next())
        .unwrap_or(&ALL[0])
}

/// Whether `model` may run on a machine with `total_ram_mb` of memory: its measured peak
/// may be at most a fifth of the memory, the rule of the Android keyboard. Dictation runs
/// beside the program the user is typing into, so the model must leave that program its
/// room. Unknown memory (0) offers every model.
pub fn fits(model: &ModelSpec, total_ram_mb: u64) -> bool {
    total_ram_mb == 0 || model.peak_ram_mb * 5 <= total_ram_mb
}

/// Bytes as decimal megabytes, rounded.
pub fn megabytes(bytes: u64) -> u64 {
    (bytes + 500_000) / 1_000_000
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn persian_and_english_offer_three_models_each_light_to_accurate() {
        let ids = |language| for_language(language).map(|m| m.id).collect::<Vec<_>>();
        assert_eq!(ids("fa"), ["shenava-stream-32m", "koochik", "koochik-plus"]);
        assert_eq!(
            ids("en"),
            [
                "en-conformer-small",
                "en-conformer-medium",
                "en-fastconformer-large"
            ]
        );
        for language in LANGUAGES {
            let models: Vec<_> = for_language(language).collect();
            let labels: Vec<_> = models.iter().map(|m| m.label_fa).collect();
            assert_eq!(labels, ["سبک", "متعادل", "دقیق"]);
            assert!(models
                .windows(2)
                .all(|w| w[0].download_bytes() <= w[1].download_bytes()));
            assert!(models
                .windows(2)
                .all(|w| w[0].peak_ram_mb <= w[1].peak_ram_mb));
            assert!(!language_name(language).is_empty());
        }
    }

    #[test]
    fn a_model_too_heavy_for_the_memory_is_not_offered() {
        let heavy = by_id("koochik-plus").unwrap();
        let light = by_id("shenava-stream-32m").unwrap();
        // A machine sold as 4 GB takes every model; 3 GB all but the accurate Persian one.
        assert!(ALL.iter().all(|model| fits(model, 3_700)));
        assert!(!fits(heavy, 2_800));
        assert!(fits(light, 1_800));
        assert!(fits(by_id("en-conformer-small").unwrap(), 1_800));
        // Unknown: offer it.
        assert!(fits(heavy, 0));
    }

    #[test]
    fn every_file_is_pinned_to_a_hash_and_served_from_our_own_address() {
        for model in ALL {
            assert!(!model.files.is_empty(), "{}", model.id);
            let names: Vec<_> = model.files.iter().map(|file| file.name).collect();
            for file in model.files {
                assert_eq!(file.sha256.len(), 64, "{}", model.id);
                assert!(file
                    .sha256
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
                assert!(file.bytes > 0);
                assert!(model
                    .url(file)
                    .starts_with("https://getmirza.ir/app/engine/models/"));
            }
            for required in model.runtime.required_files() {
                assert!(names.contains(required), "{} lacks {required}", model.id);
            }
            assert_eq!(names.len(), model.runtime.required_files().len());
        }
        let dirs: HashSet<_> = ALL.iter().map(|model| model.dir).collect();
        let ids: HashSet<_> = ALL.iter().map(|model| model.id).collect();
        assert_eq!(dirs.len(), ALL.len());
        assert_eq!(ids.len(), ALL.len());
    }

    #[test]
    fn the_addresses_are_the_android_keyboards() {
        let koochik = by_id("koochik").unwrap();
        assert_eq!(
            koochik.url(&koochik.files[1]),
            "https://getmirza.ir/app/engine/models/koochik-int8/model.onnx"
        );
        let stream = by_id("shenava-stream-32m").unwrap();
        assert_eq!(
            stream.url(&stream.files[3]),
            "https://getmirza.ir/app/engine/models/shenava-stream-32m/encoder.onnx"
        );
        assert_eq!(megabytes(stream.download_bytes()), 43);
        assert_eq!(megabytes(koochik.download_bytes()), 132);
    }

    #[test]
    fn a_new_user_gets_each_languages_light_model() {
        assert_eq!(resolve("fa", None).id, "shenava-stream-32m");
        assert_eq!(resolve("en", None).id, "en-conformer-small");
        assert!(resolve("fa", None).is_live());
        assert!(!resolve("en", None).is_live());
    }

    #[test]
    fn the_saved_choice_wins_only_for_its_own_language() {
        assert_eq!(resolve("fa", Some("koochik")).id, "koochik");
        assert_eq!(resolve("en", Some("koochik")).id, "en-conformer-small");
        // A model that is no longer in the catalog falls back to the default.
        assert_eq!(
            resolve("en", Some("parakeet-110m-en")).id,
            "en-conformer-small"
        );
    }

    #[test]
    fn the_language_is_the_saved_one_or_persian() {
        assert_eq!(pick_language(Some("en")), "en");
        assert_eq!(pick_language(Some("fa")), "fa");
        assert_eq!(pick_language(None), "fa");
        assert_eq!(pick_language(Some("xx")), "fa");
    }
}

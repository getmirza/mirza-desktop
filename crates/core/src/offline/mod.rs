//! Offline dictation: speech models that run on this machine, with the same models,
//! levels and behaviour as the Android keyboard.
//!
//! Everything here needs no engine: the catalog, the downloads, where a phrase ends,
//! numbers as digits, the two kinds of session (driven through small traits the engine
//! implements) and the choice between the online and the offline engine. The engine
//! itself (sherpa-onnx) is in the `mirza-desktop-engine` crate.

pub mod card;
pub mod catalog;
pub mod choice;
pub mod cutter;
pub mod download;
pub mod itn;
pub mod prefs;
pub mod session;
pub mod store;

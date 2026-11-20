//! Core of the Mirza desktop dictation app.
//!
//! Everything here runs without a display, a microphone or a keychain, so it is
//! tested on any machine: the live socket protocol, the sign-in flow, the
//! dictation session, the insert logic, audio conversion and the event log.
//! The Tauri crate adds the devices (microphone, clipboard, keys, keychain).

pub mod api;
pub mod audio;
pub mod auth;
pub mod dictation;
pub mod errors;
pub mod http;
pub mod insert;
pub mod log;
pub mod protocol;
pub mod recent;
pub mod secret;
pub mod session;
pub mod settings;
pub mod subscription;
pub mod transcript;

/// Production endpoints and the OAuth client. No secrets: the device flow uses a public client.
pub mod config {
    /// The AI toolkit API (`.../transcribes/realtime` hangs under it).
    pub const API_BASE: &str = "https://getmirza.ir/api/ai/v1";
    /// The sign-in server (USSO).
    pub const USSO_BASE: &str = "https://sso.getmirza.ir/api/sso/v1";
    /// OAuth client with the device-code grant.
    ///
    /// Interim: this is the browser extension's client, the only Mirza client that may use
    /// the device-code grant today. Replace it with a `mirza-desktop` client once that is
    /// registered at the sign-in server (see README, "Open issues").
    pub const CLIENT_ID: &str = "mirza-meeting-extension";
    pub const SCOPES: &str = "openid profile read write";
    pub const USER_AGENT: &str = concat!("MirzaDesktop/", env!("CARGO_PKG_VERSION"));
}

/// Makes `ring` the TLS provider of the process. Safe to call more than once.
pub fn install_tls_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

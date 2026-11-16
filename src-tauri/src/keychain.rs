//! The OS keychain: Keychain on macOS, Credential Manager on Windows, the Secret
//! Service (GNOME Keyring, KWallet) on Linux.

use keyring::{Entry, Error};
use mirza_desktop_core::secret::SecretBackend;

const SERVICE: &str = "app.getmirza.desktop";
/// The name of the stored sign-in.
pub const SESSION_ENTRY: &str = "session";

pub struct Keychain;

fn entry(key: &str) -> Result<Entry, String> {
    Entry::new(SERVICE, key).map_err(|e| e.to_string())
}

impl SecretBackend for Keychain {
    fn get(&self, key: &str) -> Result<Option<String>, String> {
        match entry(key)?.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(Error::NoEntry) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    fn set(&self, key: &str, value: &str) -> Result<(), String> {
        entry(key)?.set_password(value).map_err(|e| e.to_string())
    }

    fn delete(&self, key: &str) -> Result<(), String> {
        match entry(key)?.delete_credential() {
            Ok(()) | Err(Error::NoEntry) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }
}

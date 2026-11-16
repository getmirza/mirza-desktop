//! Keeps the sign-in tokens in the OS keychain.
//!
//! The Windows Credential Manager takes at most 2560 bytes per entry (1280 UTF-16
//! characters), and two JWTs can be longer. So one secret is stored as numbered
//! chunks behind a small header entry.

use std::sync::Mutex;

use crate::auth::{TokenStore, Tokens};

/// One keychain: named entries holding strings.
pub trait SecretBackend: Send + Sync {
    fn get(&self, key: &str) -> Result<Option<String>, String>;
    fn set(&self, key: &str, value: &str) -> Result<(), String>;
    fn delete(&self, key: &str) -> Result<(), String>;
}

/// Characters per entry: 1000 UTF-16 units stay well under the Windows limit.
pub const CHUNK_CHARS: usize = 1000;
const HEADER_PREFIX: &str = "v1:";

/// A secret of any length, stored as `<name>` (header: the chunk count) and `<name>.<i>`.
pub struct ChunkedSecret<B> {
    backend: B,
    name: String,
    chunk_chars: usize,
}

impl<B: SecretBackend> ChunkedSecret<B> {
    pub fn new(backend: B, name: &str) -> Self {
        Self {
            backend,
            name: name.to_string(),
            chunk_chars: CHUNK_CHARS,
        }
    }

    #[cfg(test)]
    fn with_chunk_chars(mut self, chunk_chars: usize) -> Self {
        self.chunk_chars = chunk_chars;
        self
    }

    fn chunk_key(&self, index: usize) -> String {
        format!("{}.{index}", self.name)
    }

    fn stored_chunks(&self) -> Result<Option<usize>, String> {
        Ok(self
            .backend
            .get(&self.name)?
            .and_then(|header| header.strip_prefix(HEADER_PREFIX)?.parse().ok()))
    }

    /// `None` when nothing is stored, or when what is stored is incomplete.
    pub fn get(&self) -> Result<Option<String>, String> {
        let Some(count) = self.stored_chunks()? else {
            return Ok(None);
        };
        let mut value = String::new();
        for index in 0..count {
            match self.backend.get(&self.chunk_key(index))? {
                Some(chunk) => value.push_str(&chunk),
                None => return Ok(None),
            }
        }
        Ok(Some(value))
    }

    pub fn set(&self, value: &str) -> Result<(), String> {
        let before = self.stored_chunks().unwrap_or(None).unwrap_or(0);
        let chars: Vec<char> = value.chars().collect();
        let chunks: Vec<String> = chars
            .chunks(self.chunk_chars)
            .map(|c| c.iter().collect())
            .collect();
        for (index, chunk) in chunks.iter().enumerate() {
            self.backend.set(&self.chunk_key(index), chunk)?;
        }
        // The header goes last: a write that stopped halfway leaves the old count.
        self.backend
            .set(&self.name, &format!("{HEADER_PREFIX}{}", chunks.len()))?;
        for index in chunks.len()..before {
            let _ = self.backend.delete(&self.chunk_key(index));
        }
        Ok(())
    }

    pub fn delete(&self) -> Result<(), String> {
        let count = self.stored_chunks()?.unwrap_or(0);
        self.backend.delete(&self.name)?;
        for index in 0..count {
            let _ = self.backend.delete(&self.chunk_key(index));
        }
        Ok(())
    }
}

/// The app's [`TokenStore`]: the keychain, with a copy in memory.
///
/// When the keychain cannot be used (a Linux session without a secret service), the
/// sign-in still works until the app closes; [`SecretTokenStore::save`] reports the
/// failure so the app can tell the user.
pub struct SecretTokenStore<B> {
    secret: ChunkedSecret<B>,
    cached: Mutex<Option<Option<Tokens>>>,
}

impl<B: SecretBackend> SecretTokenStore<B> {
    pub fn new(backend: B, name: &str) -> Self {
        Self {
            secret: ChunkedSecret::new(backend, name),
            cached: Mutex::new(None),
        }
    }
}

impl<B: SecretBackend> TokenStore for SecretTokenStore<B> {
    fn load(&self) -> Result<Option<Tokens>, String> {
        let mut cached = self
            .cached
            .lock()
            .map_err(|_| "token cache lock".to_string())?;
        if let Some(tokens) = cached.as_ref() {
            return Ok(tokens.clone());
        }
        let tokens = self
            .secret
            .get()?
            .and_then(|raw| serde_json::from_str::<Tokens>(&raw).ok())
            .filter(|tokens| !tokens.access.is_empty());
        *cached = Some(tokens.clone());
        Ok(tokens)
    }

    fn save(&self, tokens: &Tokens) -> Result<(), String> {
        if let Ok(mut cached) = self.cached.lock() {
            *cached = Some(Some(tokens.clone()));
        }
        let raw = serde_json::to_string(tokens).map_err(|e| e.to_string())?;
        self.secret.set(&raw)
    }

    fn clear(&self) -> Result<(), String> {
        if let Ok(mut cached) = self.cached.lock() {
            *cached = Some(None);
        }
        self.secret.delete()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    #[derive(Default, Clone)]
    struct FakeKeychain {
        entries: Arc<Mutex<BTreeMap<String, String>>>,
        broken: Arc<AtomicBool>,
    }

    impl FakeKeychain {
        fn keys(&self) -> Vec<String> {
            self.entries.lock().unwrap().keys().cloned().collect()
        }

        fn check(&self) -> Result<(), String> {
            if self.broken.load(Ordering::SeqCst) {
                Err("no secret service".into())
            } else {
                Ok(())
            }
        }
    }

    impl SecretBackend for FakeKeychain {
        fn get(&self, key: &str) -> Result<Option<String>, String> {
            self.check()?;
            Ok(self.entries.lock().unwrap().get(key).cloned())
        }
        fn set(&self, key: &str, value: &str) -> Result<(), String> {
            self.check()?;
            self.entries
                .lock()
                .unwrap()
                .insert(key.into(), value.into());
            Ok(())
        }
        fn delete(&self, key: &str) -> Result<(), String> {
            self.check()?;
            self.entries.lock().unwrap().remove(key);
            Ok(())
        }
    }

    #[test]
    fn a_long_secret_is_split_and_read_back() {
        let keychain = FakeKeychain::default();
        let secret = ChunkedSecret::new(keychain.clone(), "session").with_chunk_chars(4);
        secret.set("abcdefghij").unwrap();
        assert_eq!(
            keychain.keys(),
            ["session", "session.0", "session.1", "session.2"]
        );
        assert!(keychain
            .entries
            .lock()
            .unwrap()
            .values()
            .all(|v| v.chars().count() <= 4));
        assert_eq!(secret.get().unwrap().as_deref(), Some("abcdefghij"));
    }

    #[test]
    fn a_shorter_secret_leaves_no_old_chunks() {
        let keychain = FakeKeychain::default();
        let secret = ChunkedSecret::new(keychain.clone(), "session").with_chunk_chars(4);
        secret.set("abcdefghij").unwrap();
        secret.set("xyz").unwrap();
        assert_eq!(keychain.keys(), ["session", "session.0"]);
        assert_eq!(secret.get().unwrap().as_deref(), Some("xyz"));
    }

    #[test]
    fn delete_removes_every_entry() {
        let keychain = FakeKeychain::default();
        let secret = ChunkedSecret::new(keychain.clone(), "session").with_chunk_chars(4);
        secret.set("abcdefghij").unwrap();
        secret.delete().unwrap();
        assert!(keychain.keys().is_empty());
        assert_eq!(secret.get().unwrap(), None);
    }

    #[test]
    fn a_missing_chunk_reads_as_nothing_stored() {
        let keychain = FakeKeychain::default();
        let secret = ChunkedSecret::new(keychain.clone(), "session").with_chunk_chars(4);
        secret.set("abcdefghij").unwrap();
        keychain.delete("session.1").unwrap();
        assert_eq!(secret.get().unwrap(), None);
    }

    #[test]
    fn real_sized_chunks_fit_the_windows_entry_limit() {
        let keychain = FakeKeychain::default();
        let secret = ChunkedSecret::new(keychain.clone(), "session");
        let long = "x".repeat(3500);
        secret.set(&long).unwrap();
        for value in keychain.entries.lock().unwrap().values() {
            assert!(value.encode_utf16().count() * 2 <= 2560);
        }
        assert_eq!(secret.get().unwrap(), Some(long));
    }

    #[test]
    fn tokens_survive_a_restart() {
        let keychain = FakeKeychain::default();
        let tokens = Tokens {
            access: "a".repeat(1500),
            refresh: "r".repeat(900),
        };
        SecretTokenStore::new(keychain.clone(), "session")
            .save(&tokens)
            .unwrap();
        // A new store is a new run of the app.
        let after_restart = SecretTokenStore::new(keychain.clone(), "session");
        assert_eq!(after_restart.load().unwrap(), Some(tokens));
        after_restart.clear().unwrap();
        assert_eq!(
            SecretTokenStore::new(keychain, "session").load().unwrap(),
            None
        );
    }

    #[test]
    fn without_a_keychain_the_sign_in_lasts_for_this_run() {
        let keychain = FakeKeychain::default();
        keychain.broken.store(true, Ordering::SeqCst);
        let store = SecretTokenStore::new(keychain, "session");
        let tokens = Tokens {
            access: "a".into(),
            refresh: "r".into(),
        };
        assert!(store.save(&tokens).is_err());
        assert_eq!(store.load().unwrap(), Some(tokens));
        assert!(store.clear().is_err());
        assert_eq!(store.load().unwrap(), None);
    }
}

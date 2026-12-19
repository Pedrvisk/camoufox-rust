//! Encrypted secrets (bot tokens, API keys) that scripts read with
//! `secret("name")`.
//!
//! Values are sealed with ChaCha20-Poly1305 under a 32-byte key kept in
//! `<data dir>/secret.key` (created on first use, owner-only), or given
//! base64-encoded in `CAMOUFOX_AUTOMATION_KEY` (handy for containers).
//! The store only ever sees ciphertext.

use std::path::{Path, PathBuf};

use base64::Engine as _;
use camoufox_core::error::{CamoufoxError, Result};
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use rand::RngCore;

use crate::store::{data_dir, AutomationStore};

/// Env var holding the base64 key (overrides the key file).
pub const KEY_ENV: &str = "CAMOUFOX_AUTOMATION_KEY";

/// Seals and opens secret values.
#[derive(Clone)]
pub struct SecretBox {
    cipher: ChaCha20Poly1305,
}

impl SecretBox {
    /// Uses `CAMOUFOX_AUTOMATION_KEY` or `<data dir>/secret.key`, creating
    /// the file when neither exists.
    pub fn load_default() -> Result<Self> {
        if let Ok(b64) = std::env::var(KEY_ENV) {
            if !b64.trim().is_empty() {
                let key = base64::engine::general_purpose::STANDARD
                    .decode(b64.trim())
                    .map_err(|e| invalid(&format!("{KEY_ENV}: not base64: {e}")))?;
                return Self::from_key(&key);
            }
        }
        Self::load_or_create(&key_path())
    }

    /// Loads the key file at `path`, creating it with a random key.
    pub fn load_or_create(path: &Path) -> Result<Self> {
        if let Ok(bytes) = std::fs::read(path) {
            return Self::from_key(&bytes);
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut key = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut key);
        write_private(path, &key)?;
        Self::from_key(&key)
    }

    /// Builds from raw key bytes (32).
    pub fn from_key(key: &[u8]) -> Result<Self> {
        if key.len() != 32 {
            return Err(invalid("secret key must be 32 bytes"));
        }
        Ok(Self {
            cipher: ChaCha20Poly1305::new(Key::from_slice(key)),
        })
    }

    /// Encrypts to base64 (`nonce || ciphertext`).
    pub fn seal(&self, plaintext: &str) -> Result<String> {
        let mut nonce = [0u8; 12];
        rand::thread_rng().fill_bytes(&mut nonce);
        let ct = self
            .cipher
            .encrypt(Nonce::from_slice(&nonce), plaintext.as_bytes())
            .map_err(|_| invalid("could not encrypt the secret"))?;
        let mut out = nonce.to_vec();
        out.extend(ct);
        Ok(base64::engine::general_purpose::STANDARD.encode(out))
    }

    /// Decrypts what [`SecretBox::seal`] produced.
    pub fn open(&self, sealed: &str) -> Result<String> {
        let raw = base64::engine::general_purpose::STANDARD
            .decode(sealed)
            .map_err(|_| invalid("stored secret is corrupt"))?;
        if raw.len() < 12 {
            return Err(invalid("stored secret is corrupt"));
        }
        let (nonce, ct) = raw.split_at(12);
        let pt = self.cipher.decrypt(Nonce::from_slice(nonce), ct).map_err(|_| {
            invalid("could not decrypt the secret (was the key changed? see CAMOUFOX_AUTOMATION_KEY)")
        })?;
        String::from_utf8(pt).map_err(|_| invalid("stored secret is not UTF-8"))
    }
}

/// `<data dir>/secret.key`.
pub fn key_path() -> PathBuf {
    data_dir().join("secret.key")
}

/// Saves a secret.
pub async fn set_secret(
    store: &dyn AutomationStore,
    secrets: &SecretBox,
    name: &str,
    value: &str,
) -> Result<()> {
    crate::config::validate_id(name).map_err(|_| {
        invalid(&format!(
            "secret name '{name}': use letters, digits, '-', '_' or '.'"
        ))
    })?;
    store.put_secret(name, &secrets.seal(value)?).await
}

/// Reads a secret (`None` when it was never set).
pub async fn get_secret(
    store: &dyn AutomationStore,
    secrets: &SecretBox,
    name: &str,
) -> Result<Option<String>> {
    match store.get_secret(name).await? {
        Some(sealed) => secrets.open(&sealed).map(Some),
        None => Ok(None),
    }
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)?;
        f.write_all(bytes)?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        std::fs::write(path, bytes)?;
        Ok(())
    }
}

fn invalid(message: &str) -> CamoufoxError {
    CamoufoxError::Automation(message.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::SqliteAutomationStore;

    #[test]
    fn seal_open_round_trip() {
        let b = SecretBox::from_key(&[7u8; 32]).unwrap();
        let sealed = b.seal("hunter2").unwrap();
        assert!(!sealed.contains("hunter2"));
        assert_eq!(b.open(&sealed).unwrap(), "hunter2");
        // Fresh nonce each time.
        assert_ne!(sealed, b.seal("hunter2").unwrap());
        // Wrong key fails.
        let other = SecretBox::from_key(&[8u8; 32]).unwrap();
        assert!(other.open(&sealed).is_err());
    }

    #[test]
    fn key_file_is_created_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("k/secret.key");
        let a = SecretBox::load_or_create(&path).unwrap();
        let sealed = a.seal("x").unwrap();
        let b = SecretBox::load_or_create(&path).unwrap();
        assert_eq!(b.open(&sealed).unwrap(), "x");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[tokio::test]
    async fn stored_encrypted() {
        let store = SqliteAutomationStore::open_in_memory().unwrap();
        let b = SecretBox::from_key(&[1u8; 32]).unwrap();
        set_secret(&store, &b, "telegram_token", "123:abc")
            .await
            .unwrap();
        assert_ne!(
            store.get_secret("telegram_token").await.unwrap().unwrap(),
            "123:abc"
        );
        assert_eq!(
            get_secret(&store, &b, "telegram_token")
                .await
                .unwrap()
                .as_deref(),
            Some("123:abc")
        );
        assert!(set_secret(&store, &b, "bad name", "x").await.is_err());
    }
}

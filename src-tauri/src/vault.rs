//! Read-only access to the Electron vault for one-time migration.
//!
//! Electron `safeStorage` on Windows (Chromium `os_crypt`) encrypts with an
//! AES-256-GCM key kept in the profile's `Local State` file under
//! `os_crypt.encrypted_key`: base64 of `"DPAPI"` + a DPAPI-protected key.
//! Each ciphertext is `"v10"` + 12-byte nonce + ciphertext + 16-byte tag.
//!
//! `butler.json` holds `{ "vault": base64(safeStorage(JSON(Data))) }`, and
//! every value in `Data.secrets` is itself base64(safeStorage(secret)).
//! This module never writes to the Electron profile.

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use std::fmt;
use std::path::Path;

use crate::settings::VaultData;

#[derive(Debug)]
pub enum VaultError {
    Io(String),
    Format(&'static str),
    Unprotect,
    Decrypt,
}

impl fmt::Display for VaultError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VaultError::Io(e) => write!(f, "could not read profile file: {e}"),
            VaultError::Format(what) => write!(f, "unexpected vault format: {what}"),
            VaultError::Unprotect => write!(f, "Windows could not unprotect the vault key"),
            VaultError::Decrypt => write!(f, "the vault could not be decrypted"),
        }
    }
}

impl std::error::Error for VaultError {}

fn read(path: &Path) -> Result<Vec<u8>, VaultError> {
    std::fs::read(path).map_err(|e| VaultError::Io(e.kind().to_string()))
}

/// The AES key from `Local State`, unprotected with DPAPI.
pub struct LegacyKey(Vec<u8>);

impl LegacyKey {
    pub fn load(profile: &Path) -> Result<Self, VaultError> {
        let state: serde_json::Value = serde_json::from_slice(&read(&profile.join("Local State"))?)
            .map_err(|_| VaultError::Format("Local State is not JSON"))?;
        let encoded = state
            .pointer("/os_crypt/encrypted_key")
            .and_then(|v| v.as_str())
            .ok_or(VaultError::Format("os_crypt.encrypted_key missing"))?;
        let raw = B64
            .decode(encoded)
            .map_err(|_| VaultError::Format("encrypted_key is not base64"))?;
        let protected = raw
            .strip_prefix(b"DPAPI")
            .ok_or(VaultError::Format("encrypted_key lacks DPAPI prefix"))?;
        let key = dpapi_unprotect(protected)?;
        if key.len() != 32 {
            return Err(VaultError::Format("vault key is not 256-bit"));
        }
        Ok(Self(key))
    }

    /// Decrypt one `safeStorage` ciphertext.
    pub fn decrypt(&self, data: &[u8]) -> Result<Vec<u8>, VaultError> {
        let body = data
            .strip_prefix(b"v10")
            .ok_or(VaultError::Format("ciphertext lacks v10 prefix"))?;
        if body.len() < 12 + 16 {
            return Err(VaultError::Format("ciphertext too short"));
        }
        let (nonce, sealed) = body.split_at(12);
        let cipher = Aes256Gcm::new_from_slice(&self.0).map_err(|_| VaultError::Decrypt)?;
        cipher
            .decrypt(Nonce::from_slice(nonce), sealed)
            .map_err(|_| VaultError::Decrypt)
    }

    /// Decrypt a base64 `safeStorage` value to UTF-8.
    pub fn decrypt_b64(&self, value: &str) -> Result<String, VaultError> {
        let bytes = B64
            .decode(value)
            .map_err(|_| VaultError::Format("value is not base64"))?;
        String::from_utf8(self.decrypt(&bytes)?)
            .map_err(|_| VaultError::Format("value is not UTF-8"))
    }
}

/// Decrypted Electron vault. `data.secrets` values remain encrypted; use
/// [`LegacyVault::secret`] to decrypt one.
pub struct LegacyVault {
    key: LegacyKey,
    pub data: VaultData,
    /// Whether the saved settings carried `onboardingCompleted` at all
    /// (Electron treats an absent flag as "completed if accounts exist").
    pub onboarding_flag_present: bool,
    /// Settings fields that had unusable values and were reset to defaults.
    pub dropped_settings: Vec<String>,
}

impl LegacyVault {
    /// True when the directory holds an Electron MISO profile.
    pub fn exists(profile: &Path) -> bool {
        profile.join("butler.json").is_file()
    }

    pub fn open(profile: &Path) -> Result<Self, VaultError> {
        let key = LegacyKey::load(profile)?;
        let file: serde_json::Value = serde_json::from_slice(&read(&profile.join("butler.json"))?)
            .map_err(|_| VaultError::Format("butler.json is not JSON"))?;
        // Profiles from before encryption keep Data at the top level.
        let raw = match file.get("vault") {
            Some(serde_json::Value::String(vault)) => {
                serde_json::from_str(&key.decrypt_b64(vault)?)
                    .map_err(|_| VaultError::Format("vault is not valid data"))?
            }
            Some(_) => return Err(VaultError::Format("vault is not a string")),
            None => file,
        };
        let onboarding_flag_present = raw
            .pointer("/settings/onboardingCompleted")
            .is_some_and(|v| !v.is_null());
        let mut raw = raw;
        let saved = raw
            .as_object_mut()
            .and_then(|o| o.remove("settings"))
            .unwrap_or(serde_json::Value::Null);
        let (settings, dropped_settings) = crate::settings::Settings::from_saved(&saved)
            .map_err(|_| VaultError::Format("saved accounts are invalid"))?;
        let mut data: VaultData = serde_json::from_value(raw)
            .map_err(|_| VaultError::Format("vault is not valid data"))?;
        data.settings = settings;
        Ok(Self {
            key,
            data,
            onboarding_flag_present,
            dropped_settings,
        })
    }

    pub fn secret(&self, name: &str) -> Result<Option<String>, VaultError> {
        match self.data.secrets.get(name) {
            None => Ok(None),
            Some(v) if v.is_empty() => Ok(None),
            Some(v) => self.key.decrypt_b64(v).map(Some),
        }
    }
}

fn dpapi_unprotect(data: &[u8]) -> Result<Vec<u8>, VaultError> {
    crate::dpapi::unprotect(data, &[]).map_err(|_| VaultError::Unprotect)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unknown_ciphertext_prefix() {
        let key = LegacyKey(vec![0; 32]);
        assert!(matches!(
            key.decrypt(b"v20xxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"),
            Err(VaultError::Format(_))
        ));
    }

    #[test]
    fn round_trips_v10_aes_gcm() {
        let key = vec![7u8; 32];
        let cipher = Aes256Gcm::new_from_slice(&key).unwrap();
        let nonce = [3u8; 12];
        let sealed = cipher
            .encrypt(Nonce::from_slice(&nonce), b"hello".as_ref())
            .unwrap();
        let mut data = b"v10".to_vec();
        data.extend_from_slice(&nonce);
        data.extend_from_slice(&sealed);
        assert_eq!(LegacyKey(key).decrypt(&data).unwrap(), b"hello");
    }

    fn synthetic() -> (std::path::PathBuf, serde_json::Value) {
        let dir = std::path::PathBuf::from(
            std::env::var("MISO_SYNTHETIC_PROFILE").expect("set MISO_SYNTHETIC_PROFILE"),
        );
        let expected =
            serde_json::from_slice(&std::fs::read(dir.join("expected.json")).unwrap()).unwrap();
        (dir, expected)
    }

    /// Decrypts a synthetic profile written by Electron `safeStorage`:
    /// `node scripts/make-synthetic-vault.mjs <dir>` then
    /// `MISO_SYNTHETIC_PROFILE=<dir> cargo test -- --ignored`.
    /// Never point it at a real user profile.
    #[test]
    #[ignore = "needs MISO_SYNTHETIC_PROFILE from scripts/make-synthetic-vault.mjs"]
    fn decrypts_synthetic_electron_profile() {
        let (dir, expected) = synthetic();
        let vault = LegacyVault::open(&dir).expect("open synthetic vault");
        assert!(
            vault.dropped_settings.is_empty(),
            "{:?}",
            vault.dropped_settings
        );
        assert!(vault.onboarding_flag_present);
        assert_eq!(
            serde_json::to_value(&vault.data.settings).unwrap(),
            expected["settings"]
        );
        let secrets = expected["secrets"].as_object().unwrap();
        assert_eq!(vault.data.secrets.len(), secrets.len());
        for (name, value) in secrets {
            assert_eq!(
                vault.secret(name).unwrap().as_deref(),
                value.as_str(),
                "{name}"
            );
        }
        assert_eq!(
            serde_json::to_value(&vault.data.cache).unwrap(),
            expected["cache"]
        );
        let fired = expected["fired"].as_object().unwrap();
        assert_eq!(vault.data.fired.len(), fired.len());
        for (key, at) in fired {
            assert_eq!(vault.data.fired.get(key).copied(), at.as_f64(), "{key}");
        }
        assert_eq!(vault.secret("missing").unwrap(), None);
    }
}

//! Encrypted local state for the Rust build (port of src/main/settings/store.ts).
//!
//! The whole vault is one DPAPI-sealed JSON document in the Rust data
//! directory. Secrets are stored in plain text *inside* that sealed document,
//! so a secret is never written unencrypted. On first start the Electron
//! vault is migrated read-only; a vault or legacy profile that cannot be
//! decrypted is an error and is never replaced with empty data.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use crate::profile::Paths;
use crate::settings::Settings;
use crate::vault::{LegacyVault, VaultError};

pub const FILE: &str = "vault.bin";
const MAGIC: &[u8] = b"MISO-VAULT-1\n";
const ENTROPY: &[u8] = b"dev.butler.desktop vault";
const CACHE_LIMIT: usize = 2000;
const CACHE_FIELDS: [&str; 11] = [
    "id",
    "calendarId",
    "calendarZone",
    "defaultOffsets",
    "summary",
    "start",
    "end",
    "status",
    "recurringEventId",
    "recurrence",
    "reminders",
];

#[derive(Debug)]
pub enum StoreError {
    /// The Rust vault exists but cannot be decrypted or parsed.
    Unreadable,
    /// The Electron profile exists but cannot be migrated.
    Legacy(VaultError),
    /// The OS refused to protect data.
    Encryption,
    Io(std::io::ErrorKind),
}

impl StoreError {
    /// Support codes shown at startup, matching the Electron build where one exists.
    pub fn code(&self) -> &'static str {
        match self {
            StoreError::Unreadable => "VAULT_UNREADABLE",
            StoreError::Legacy(_) => "LEGACY_VAULT_UNREADABLE",
            StoreError::Encryption => "ENCRYPTION_FAILED",
            StoreError::Io(std::io::ErrorKind::PermissionDenied) => "STORAGE_ACCESS_DENIED",
            StoreError::Io(_) => "STORAGE_OPEN_FAILED",
        }
    }
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::Unreadable => write!(f, "The saved vault cannot be unlocked."),
            StoreError::Legacy(e) => {
                write!(f, "The previous MISO profile could not be migrated: {e}.")
            }
            StoreError::Encryption => write!(f, "Windows could not protect local storage."),
            StoreError::Io(_) => write!(f, "The settings file could not be opened."),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<std::io::Error> for StoreError {
    fn from(e: std::io::Error) -> Self {
        StoreError::Io(e.kind())
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Data {
    settings: Settings,
    /// Plain text inside the sealed vault.
    secrets: BTreeMap<String, String>,
    cache: Vec<Value>,
    fired: BTreeMap<String, f64>,
    /// Electron profile this vault was migrated from, for diagnostics.
    #[serde(skip_serializing_if = "Option::is_none")]
    migrated_from: Option<String>,
}

pub struct Store {
    dir: PathBuf,
    data: Data,
}

/// Electron's onboarding migration: an absent flag means "completed if any
/// account exists"; profiles without accounts are never complete.
pub fn apply_onboarding_rules(settings: &mut Settings, flag_present: bool) {
    if !flag_present {
        settings.onboarding_completed = !settings.accounts.is_empty();
    }
    if settings.accounts.is_empty() {
        settings.onboarding_completed = false;
    }
}

/// Keep only the event fields the agenda and reminders use (store.ts `cache`).
pub fn normalize_cache(events: &[Value]) -> Vec<Value> {
    events
        .iter()
        .take(CACHE_LIMIT)
        .map(|event| {
            let mut out = Map::new();
            for field in CACHE_FIELDS {
                if let Some(v) = event.get(field).filter(|v| !v.is_null()) {
                    out.insert(field.into(), v.clone());
                }
            }
            let private: Map<String, Value> = ["petApp", "petCategory"]
                .into_iter()
                .filter_map(|k| {
                    event
                        .pointer(&format!("/extendedProperties/private/{k}"))
                        .and_then(Value::as_str)
                        .map(|v| (k.to_string(), Value::String(v.into())))
                })
                .collect();
            out.insert(
                "extendedProperties".into(),
                serde_json::json!({ "private": private }),
            );
            Value::Object(out)
        })
        .collect()
}

impl Store {
    pub fn open(paths: &Paths) -> Result<Self, StoreError> {
        std::fs::create_dir_all(&paths.data)?;
        let file = paths.data.join(FILE);
        let mut store = if file.exists() {
            Self {
                dir: paths.data.clone(),
                data: Self::load(&file)?,
            }
        } else {
            let data = match paths.legacy.as_deref().filter(|p| LegacyVault::exists(p)) {
                Some(legacy) => Self::migrate(legacy)?,
                None => Data::default(),
            };
            let store = Self {
                dir: paths.data.clone(),
                data,
            };
            store.persist()?;
            store
        };
        // Repair profiles saved before last-account removal reset onboarding.
        if store.data.settings.accounts.is_empty() && store.data.settings.onboarding_completed {
            store.data.settings.onboarding_completed = false;
            store.persist()?;
        }
        Ok(store)
    }

    fn load(file: &Path) -> Result<Data, StoreError> {
        let bytes = std::fs::read(file)?;
        let sealed = bytes.strip_prefix(MAGIC).ok_or(StoreError::Unreadable)?;
        let plain = crate::dpapi::unprotect(sealed, ENTROPY).map_err(|_| StoreError::Unreadable)?;
        serde_json::from_slice(&plain).map_err(|_| StoreError::Unreadable)
    }

    fn migrate(legacy: &Path) -> Result<Data, StoreError> {
        let vault = LegacyVault::open(legacy).map_err(StoreError::Legacy)?;
        if cfg!(debug_assertions) && !vault.dropped_settings.is_empty() {
            eprintln!(
                "[store] migration reset unusable settings: {:?}",
                vault.dropped_settings
            );
        }
        let mut settings = vault.data.settings.clone();
        apply_onboarding_rules(&mut settings, vault.onboarding_flag_present);
        let mut secrets = BTreeMap::new();
        for name in vault.data.secrets.keys() {
            // All-or-nothing: a partially migrated vault would lose accounts silently.
            if let Some(value) = vault.secret(name).map_err(StoreError::Legacy)? {
                secrets.insert(name.clone(), value);
            }
        }
        Ok(Data {
            settings,
            secrets,
            cache: normalize_cache(&vault.data.cache),
            fired: vault.data.fired.clone(),
            migrated_from: Some(legacy.display().to_string()),
        })
    }

    fn persist(&self) -> Result<(), StoreError> {
        let plain = serde_json::to_vec(&self.data).map_err(|_| StoreError::Encryption)?;
        let sealed = crate::dpapi::protect(&plain, ENTROPY).map_err(|_| StoreError::Encryption)?;
        let mut bytes = MAGIC.to_vec();
        bytes.extend_from_slice(&sealed);
        // Write then rename so a crash never leaves a truncated vault.
        let tmp = self.dir.join(format!("{FILE}.tmp"));
        std::fs::write(&tmp, &bytes)?;
        std::fs::rename(&tmp, self.dir.join(FILE))?;
        Ok(())
    }

    /// Apply `change` and persist; the in-memory state is restored on failure.
    fn commit(&mut self, change: impl FnOnce(&mut Data)) -> Result<(), StoreError> {
        let previous = self.data.clone();
        change(&mut self.data);
        self.persist().inspect_err(|_| self.data = previous)
    }

    pub fn migrated_from(&self) -> Option<&str> {
        self.data.migrated_from.as_deref()
    }

    pub fn settings(&self) -> &Settings {
        &self.data.settings
    }

    pub fn save(&mut self, change: impl FnOnce(&mut Settings)) -> Result<(), StoreError> {
        let mut next = self.data.settings.clone();
        change(&mut next);
        if next == self.data.settings {
            return Ok(());
        }
        self.commit(|d| d.settings = next)
    }

    pub fn secret(&self, name: &str) -> Option<&str> {
        self.data
            .secrets
            .get(name)
            .map(String::as_str)
            .filter(|v| !v.is_empty())
    }

    /// Store a secret; an empty value removes it.
    pub fn set_secret(&mut self, name: &str, value: &str) -> Result<(), StoreError> {
        self.commit(|d| {
            if value.is_empty() {
                d.secrets.remove(name);
            } else {
                d.secrets.insert(name.into(), value.into());
            }
        })
    }

    /// Save AI settings and key together (store.ts `saveAI`).
    pub fn save_ai(
        &mut self,
        change: impl FnOnce(&mut Settings),
        key_name: &str,
        key: Option<&str>,
    ) -> Result<(), StoreError> {
        self.commit(|d| {
            change(&mut d.settings);
            if let Some(key) = key.filter(|k| !k.is_empty()) {
                d.secrets.insert(key_name.into(), key.into());
            }
        })
    }

    pub fn cache(&self) -> &[Value] {
        &self.data.cache
    }

    pub fn set_cache(&mut self, events: &[Value]) -> Result<(), StoreError> {
        let normalized = normalize_cache(events);
        if normalized == self.data.cache {
            return Ok(());
        }
        self.commit(|d| d.cache = normalized)
    }

    pub fn fired(&self) -> &BTreeMap<String, f64> {
        &self.data.fired
    }

    pub fn set_fired(&mut self, fired: BTreeMap<String, f64>) -> Result<(), StoreError> {
        self.commit(|d| d.fired = fired)
    }

    /// Clear personal data but keep a custom Google OAuth client.
    pub fn reset_personal_data(&mut self) -> Result<(), StoreError> {
        let client_id = self.data.settings.google_client_id.clone();
        let client_secret = self.data.secrets.get("googleClientSecret").cloned();
        self.commit(|d| {
            let migrated_from = d.migrated_from.take();
            *d = Data {
                settings: Settings {
                    google_client_id: client_id,
                    ..Settings::default()
                },
                migrated_from,
                ..Data::default()
            };
            if let Some(secret) = client_secret {
                d.secrets.insert("googleClientSecret".into(), secret);
            }
        })
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::profile::LegacySource;
    use crate::settings::GoogleAccount;
    use serde_json::json;

    fn paths(name: &str, legacy: Option<PathBuf>) -> Paths {
        let data = std::env::temp_dir().join(format!("miso-store-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        Paths {
            legacy,
            legacy_source: LegacySource::Explicit,
            data,
        }
    }

    fn account() -> GoogleAccount {
        GoogleAccount {
            id: "a".into(),
            email: "synthetic@example.com".into(),
            pet_calendars: Default::default(),
        }
    }

    #[test]
    fn fresh_store_persists_and_reopens_encrypted() {
        let p = paths("fresh", None);
        let mut store = Store::open(&p).unwrap();
        store.save(|s| s.skin = "midnight".into()).unwrap();
        store
            .set_secret("googleRefreshToken:a", "token-123")
            .unwrap();
        let raw = std::fs::read(p.data.join(FILE)).unwrap();
        assert!(raw.starts_with(MAGIC));
        assert!(!String::from_utf8_lossy(&raw).contains("token-123"));
        let reopened = Store::open(&p).unwrap();
        assert_eq!(reopened.settings().skin, "midnight");
        assert_eq!(reopened.secret("googleRefreshToken:a"), Some("token-123"));
        let _ = std::fs::remove_dir_all(p.data);
    }

    #[test]
    fn unreadable_vault_is_an_error_and_is_not_replaced() {
        let p = paths("corrupt", None);
        std::fs::create_dir_all(&p.data).unwrap();
        std::fs::write(p.data.join(FILE), b"MISO-VAULT-1\ngarbage").unwrap();
        assert!(matches!(Store::open(&p), Err(StoreError::Unreadable)));
        assert_eq!(
            std::fs::read(p.data.join(FILE)).unwrap(),
            b"MISO-VAULT-1\ngarbage"
        );
        let _ = std::fs::remove_dir_all(p.data);
    }

    #[test]
    fn empty_secret_removes_and_ai_save_is_atomic() {
        let p = paths("secrets", None);
        let mut store = Store::open(&p).unwrap();
        store.set_secret("x", "1").unwrap();
        store.set_secret("x", "").unwrap();
        assert_eq!(store.secret("x"), None);
        store
            .save_ai(|s| s.model = "m".into(), "aiKey:test", Some("k"))
            .unwrap();
        assert_eq!(store.settings().model, "m");
        assert_eq!(store.secret("aiKey:test"), Some("k"));
        let _ = std::fs::remove_dir_all(p.data);
    }

    #[test]
    fn reset_keeps_custom_oauth_client_only() {
        let p = paths("reset", None);
        let mut store = Store::open(&p).unwrap();
        store
            .save(|s| {
                s.google_client_id = "client".into();
                s.accounts.push(account());
            })
            .unwrap();
        store.set_secret("googleClientSecret", "cs").unwrap();
        store.set_secret("googleRefreshToken:a", "rt").unwrap();
        store.reset_personal_data().unwrap();
        assert_eq!(store.settings().google_client_id, "client");
        assert!(store.settings().accounts.is_empty());
        assert_eq!(store.secret("googleClientSecret"), Some("cs"));
        assert_eq!(store.secret("googleRefreshToken:a"), None);
        let _ = std::fs::remove_dir_all(p.data);
    }

    #[test]
    fn onboarding_rules_match_electron() {
        let mut s = Settings::default();
        s.accounts.push(account());
        apply_onboarding_rules(&mut s, false);
        assert!(s.onboarding_completed, "absent flag + accounts = completed");
        s.onboarding_completed = false;
        apply_onboarding_rules(&mut s, true);
        assert!(!s.onboarding_completed, "explicit false survives");
        s.accounts.clear();
        s.onboarding_completed = true;
        apply_onboarding_rules(&mut s, true);
        assert!(!s.onboarding_completed, "no accounts = not completed");
    }

    #[test]
    fn cache_keeps_only_known_fields() {
        let events = vec![json!({
            "id": "e1", "summary": "Standup", "description": "private notes",
            "attendees": [{"email": "x@example.com"}],
            "extendedProperties": {"private": {"petApp": "1", "other": "drop"}}
        })];
        let out = normalize_cache(&events);
        assert_eq!(out[0]["summary"], "Standup");
        assert!(out[0].get("description").is_none());
        assert!(out[0].get("attendees").is_none());
        assert_eq!(
            out[0]["extendedProperties"]["private"],
            json!({"petApp": "1"})
        );
        assert_eq!(normalize_cache(&vec![json!({}); 2500]).len(), 2000);
    }

    #[test]
    fn missing_legacy_profile_starts_fresh() {
        let p = paths(
            "nolegacy",
            Some(std::env::temp_dir().join("miso-no-such-profile")),
        );
        let store = Store::open(&p).unwrap();
        assert!(store.migrated_from().is_none());
        assert!(!store.settings().onboarding_completed);
        let _ = std::fs::remove_dir_all(p.data);
    }

    fn synthetic() -> (std::path::PathBuf, serde_json::Value) {
        let dir = std::path::PathBuf::from(
            std::env::var("MISO_SYNTHETIC_PROFILE").expect("set MISO_SYNTHETIC_PROFILE"),
        );
        let expected =
            serde_json::from_slice(&std::fs::read(dir.join("expected.json")).unwrap()).unwrap();
        (dir, expected)
    }

    /// `node scripts/make-synthetic-vault.mjs <dir>` then
    /// `MISO_SYNTHETIC_PROFILE=<dir> cargo test -- --ignored`.
    #[test]
    #[ignore = "needs MISO_SYNTHETIC_PROFILE from scripts/make-synthetic-vault.mjs"]
    fn migrates_synthetic_electron_profile_read_only() {
        let (legacy, expected) = synthetic();
        let before = std::fs::read(legacy.join("butler.json")).unwrap();
        let p = paths("migrate", Some(legacy.clone()));
        let store = Store::open(&p).unwrap();
        // Every field and secret survives; the cache is reduced to its allow-list.
        assert_eq!(
            serde_json::to_value(store.settings()).unwrap(),
            expected["settings"]
        );
        for (name, value) in expected["secrets"].as_object().unwrap() {
            assert_eq!(store.secret(name), value.as_str(), "{name}");
        }
        let cached: Vec<Value> = expected["cache"].as_array().unwrap().clone();
        assert_eq!(store.cache(), normalize_cache(&cached).as_slice());
        assert!(store.cache()[0].get("description").is_none());
        assert_eq!(
            store.cache()[0]["extendedProperties"]["private"],
            json!({"petApp": "miso", "petCategory": "task"})
        );
        let fired = expected["fired"].as_object().unwrap();
        assert_eq!(store.fired().len(), fired.len());
        for (key, at) in fired {
            assert_eq!(store.fired().get(key).copied(), at.as_f64(), "{key}");
        }
        assert!(store.migrated_from().is_some());
        assert_eq!(
            std::fs::read(legacy.join("butler.json")).unwrap(),
            before,
            "legacy untouched"
        );
        // Second open reads the Rust vault, not the legacy one.
        let reopened = Store::open(&p).unwrap();
        assert_eq!(
            serde_json::to_value(reopened.settings()).unwrap(),
            expected["settings"]
        );
        let _ = std::fs::remove_dir_all(p.data);
    }
}

//! Settings model mirroring `Settings` in `src/shared/types.ts` and the
//! defaults in `src/main/settings/store.ts`. Field names serialize in
//! camelCase so the renderer receives the same JSON shape as from Electron.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct PetCalendars {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reminder: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GoogleAccount {
    pub id: String,
    pub email: String,
    #[serde(default)]
    pub pet_calendars: PetCalendars,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct Position {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub google_client_id: String,
    pub model: String,
    pub selected_calendars: Vec<String>,
    pub pet_calendars: PetCalendars,
    pub ai_provider: String,
    pub ai_base_url: String,
    pub ai_key_required: bool,
    pub ai_validation_fingerprint: String,
    pub ai_enabled: bool,
    pub assistant_mode: String,
    pub onboarding_completed: bool,
    pub accounts: Vec<GoogleAccount>,
    pub default_account_id: String,
    pub hotkey: String,
    pub meeting_lead: u32,
    pub poll_minutes: u32,
    pub sound: bool,
    pub start_at_login: bool,
    pub skin: String,
    pub quiet_start: String,
    pub quiet_end: String,
    pub paused: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position: Option<Position>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            google_client_id: String::new(),
            model: "claude-sonnet-4-6".into(),
            selected_calendars: Vec::new(),
            pet_calendars: PetCalendars::default(),
            meeting_lead: 10,
            ai_provider: "anthropic".into(),
            ai_base_url: String::new(),
            ai_key_required: true,
            ai_validation_fingerprint: String::new(),
            ai_enabled: false,
            assistant_mode: "ai".into(),
            onboarding_completed: false,
            accounts: Vec::new(),
            default_account_id: String::new(),
            hotkey: "Ctrl+Alt+B".into(),
            poll_minutes: 3,
            sound: false,
            start_at_login: false,
            skin: "ginger".into(),
            quiet_start: String::new(),
            quiet_end: String::new(),
            paused: false,
            position: None,
        }
    }
}

/// Settings fields whose bad values must stop migration rather than fall
/// back to defaults (losing them would disconnect accounts).
const STRICT_FIELDS: [&str; 1] = ["accounts"];

impl Settings {
    /// Parse saved settings like Electron does (it never validates on load):
    /// unknown fields are ignored and a field with an unexpected type or
    /// `null` falls back to its default. Returns the dropped field names.
    /// Errors only when a strict field (accounts) is invalid.
    pub fn from_saved(value: &serde_json::Value) -> Result<(Self, Vec<String>), String> {
        let Some(raw) = value.as_object() else {
            return if value.is_null() {
                Ok((Self::default(), Vec::new()))
            } else {
                Err("settings is not an object".into())
            };
        };
        if let Ok(settings) = serde_json::from_value::<Self>(value.clone()) {
            return Ok((settings, Vec::new()));
        }
        let mut merged = match serde_json::to_value(Self::default()) {
            Ok(serde_json::Value::Object(map)) => map,
            _ => return Err("defaults did not serialize".into()),
        };
        let mut dropped = Vec::new();
        for (key, field) in raw {
            let mut candidate = merged.clone();
            candidate.insert(key.clone(), field.clone());
            if serde_json::from_value::<Self>(serde_json::Value::Object(candidate.clone())).is_ok()
            {
                merged = candidate;
            } else if STRICT_FIELDS.contains(&key.as_str()) {
                return Err(format!("settings.{key} is invalid"));
            } else {
                dropped.push(key.clone());
            }
        }
        serde_json::from_value(serde_json::Value::Object(merged))
            .map(|settings| (settings, dropped))
            .map_err(|_| "settings could not be rebuilt".into())
    }
}

/// Decrypted contents of the Electron vault (`Data` in store.ts). Secrets are
/// kept as the still-encrypted base64 strings they are stored as.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct VaultData {
    pub settings: Settings,
    pub secrets: BTreeMap<String, String>,
    pub cache: Vec<serde_json::Value>,
    pub fired: BTreeMap<String, f64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_serialize_in_renderer_shape() {
        let json = serde_json::to_value(Settings::default()).unwrap();
        assert_eq!(json["hotkey"], "Ctrl+Alt+B");
        assert_eq!(json["assistantMode"], "ai");
        assert_eq!(json["pollMinutes"], 3);
        assert!(json.get("position").is_none());
    }

    #[test]
    fn saved_settings_drop_bad_fields_but_keep_accounts_strict() {
        let raw = serde_json::json!({
            "hotkey": null, "meetingLead": "ten", "skin": "midnight", "unknownFutureField": 1,
            "accounts": [{"id": "a", "email": "x@example.com", "petCalendars": {}}]
        });
        let (s, mut dropped) = Settings::from_saved(&raw).unwrap();
        dropped.sort();
        assert_eq!(dropped, ["hotkey", "meetingLead"]);
        assert_eq!(s.hotkey, "Ctrl+Alt+B");
        assert_eq!(s.meeting_lead, 10);
        assert_eq!(s.skin, "midnight");
        assert_eq!(s.accounts.len(), 1);
        let bad = serde_json::json!({ "accounts": [{ "id": 5 }] });
        assert!(Settings::from_saved(&bad).is_err());
        assert_eq!(
            Settings::from_saved(&serde_json::Value::Null).unwrap().0,
            Settings::default()
        );
    }

    #[test]
    fn partial_electron_settings_fill_defaults() {
        let s: Settings =
            serde_json::from_str(r#"{"skin":"midnight","accounts":[{"id":"a","email":"x@example.com","petCalendars":{"task":"acct:a:t"}}]}"#)
                .unwrap();
        assert_eq!(s.skin, "midnight");
        assert_eq!(s.meeting_lead, 10);
        assert_eq!(
            s.accounts[0].pet_calendars.task.as_deref(),
            Some("acct:a:t")
        );
    }
}

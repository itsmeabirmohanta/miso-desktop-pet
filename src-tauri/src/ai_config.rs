//! Port of src/shared/ai.ts plus the AI fingerprint from src/main/index.ts.

use regex::Regex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::LazyLock;

use crate::error::Failure;
use crate::settings::Settings;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Anthropic,
    Openai,
    Gemini,
    Compatible,
    Ollama,
}

pub struct ProviderInfo {
    pub label: &'static str,
    pub base_url: &'static str,
}

impl Provider {
    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "anthropic" => Self::Anthropic,
            "openai" => Self::Openai,
            "gemini" => Self::Gemini,
            "compatible" => Self::Compatible,
            "ollama" => Self::Ollama,
            _ => return None,
        })
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Anthropic => "anthropic",
            Self::Openai => "openai",
            Self::Gemini => "gemini",
            Self::Compatible => "compatible",
            Self::Ollama => "ollama",
        }
    }
    pub fn info(self) -> ProviderInfo {
        let (label, base_url) = match self {
            Self::Anthropic => ("Anthropic / Claude", "https://api.anthropic.com/v1"),
            Self::Openai => ("OpenAI", "https://api.openai.com/v1"),
            Self::Gemini => (
                "Google Gemini",
                "https://generativelanguage.googleapis.com/v1beta",
            ),
            Self::Compatible => ("Other / OpenAI-compatible", ""),
            Self::Ollama => ("Ollama / local model", "http://localhost:11434/v1"),
        };
        ProviderInfo { label, base_url }
    }
    pub fn label(self) -> &'static str {
        self.info().label
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AiConfig {
    pub provider: Provider,
    pub model: String,
    pub base_url: String,
    pub key_required: bool,
}

pub fn ai_config(settings: &Settings) -> AiConfig {
    let provider = Provider::parse(&settings.ai_provider).unwrap_or(Provider::Anthropic);
    let base = settings.ai_base_url.trim();
    AiConfig {
        provider,
        model: settings.model.trim().to_string(),
        base_url: if base.is_empty() {
            provider.info().base_url.to_string()
        } else {
            base.to_string()
        },
        key_required: if matches!(provider, Provider::Ollama | Provider::Compatible) {
            settings.ai_key_required
        } else {
            true
        },
    }
}

/// `normalizeBaseUrl`: WHATWG URL serialization without trailing slashes.
pub fn normalize_base_url(value: &str) -> Result<String, Failure> {
    let url = url::Url::parse(value).map_err(|_| {
        Failure::msg("Enter a valid API base URL, including https:// or http://localhost.")
    })?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(Failure::msg(
            "Put credentials in the API key field, not the API URL.",
        ));
    }
    let host = url.host_str().unwrap_or("");
    let local = ["localhost", "127.0.0.1", "[::1]"].contains(&host);
    if url.scheme() != "https" && !(url.scheme() == "http" && local) {
        return Err(Failure::msg(
            "Remote API endpoints require HTTPS. Localhost can use HTTP.",
        ));
    }
    Ok(url.as_str().trim_end_matches('/').to_string())
}

static ENDPOINT_SUFFIX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"/(?:chat/completions|messages|models/[^/]+:generateContent|models)$").unwrap()
});

/// `providerBaseUrl`: tolerate pasted endpoint paths and bare official origins.
pub fn provider_base_url(provider: Provider, value: &str) -> Result<String, Failure> {
    let official = provider.info().base_url;
    let input = if value.trim().is_empty() {
        official
    } else {
        value.trim()
    };
    let mut base = normalize_base_url(input)?;
    base = ENDPOINT_SUFFIX.replace(&base, "").into_owned();
    let official_url = url::Url::parse(if official.is_empty() { &base } else { official }).ok();
    if let (Ok(b), Some(o)) = (url::Url::parse(&base), official_url) {
        if b.origin() == o.origin() && b.path() == "/" && !official.is_empty() {
            base = official.to_string();
        }
    }
    Ok(base)
}

pub fn clean_api_key(value: &str) -> Result<String, Failure> {
    let mut key = value.trim();
    if key.len() >= 2
        && ((key.starts_with('"') && key.ends_with('"'))
            || (key.starts_with('\'') && key.ends_with('\'')))
    {
        key = key[1..key.len() - 1].trim();
    }
    let key = if key.len() >= 7 && key[..7].eq_ignore_ascii_case("bearer ") {
        key[7..].trim_start()
    } else {
        key
    };
    let key = key.trim();
    if key.chars().any(char::is_whitespace) {
        return Err(Failure::msg(
            "The API key contains spaces or line breaks. Paste only the key, without a command or URL.",
        ));
    }
    Ok(key.to_string())
}

pub fn ai_secret_name(config: &AiConfig) -> Result<String, Failure> {
    Ok(format!(
        "ai:{}:{}",
        config.provider.as_str(),
        normalize_base_url(&config.base_url)?
    ))
}

/// `configFingerprint`: sha256 of the same JSON text Electron hashed
/// (key order provider, model, baseUrl, keyRequired, key). Empty when the
/// configuration is incomplete or invalid.
pub fn config_fingerprint(config: &AiConfig, key: Option<&str>) -> String {
    if config.model.is_empty() || (config.key_required && key.is_none()) {
        return String::new();
    }
    let Ok(base) = normalize_base_url(&config.base_url) else {
        return String::new();
    };
    let s = |v: &str| serde_json::to_string(v).unwrap_or_default();
    let text = format!(
        "{{\"provider\":{},\"model\":{},\"baseUrl\":{},\"keyRequired\":{},\"key\":{}}}",
        s(config.provider.as_str()),
        s(&config.model),
        s(&base),
        config.key_required,
        s(key.unwrap_or("")),
    );
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(provider: Provider, model: &str, base: &str, key_required: bool) -> AiConfig {
        AiConfig {
            provider,
            model: model.into(),
            base_url: base.into(),
            key_required,
        }
    }

    /// Vectors produced by the TypeScript implementation
    /// (scripts/ai-fingerprint-vectors.mjs). They must never change, or
    /// migrated users would see their AI setup as unverified.
    #[test]
    fn fingerprint_matches_electron_vectors() {
        let cases = include_str!("../tests/fingerprint-vectors.json");
        let vectors: Vec<serde_json::Value> = serde_json::from_str(cases).unwrap();
        assert!(vectors.len() >= 5);
        for v in vectors {
            let c = config(
                Provider::parse(v["provider"].as_str().unwrap()).unwrap(),
                v["model"].as_str().unwrap(),
                v["baseUrl"].as_str().unwrap(),
                v["keyRequired"].as_bool().unwrap(),
            );
            let key = v["key"].as_str();
            assert_eq!(
                config_fingerprint(&c, key),
                v["fingerprint"].as_str().unwrap(),
                "{v}"
            );
        }
    }

    #[test]
    fn base_urls_normalize() {
        assert_eq!(
            normalize_base_url("https://API.openai.com/v1/").unwrap(),
            "https://api.openai.com/v1"
        );
        assert_eq!(
            normalize_base_url("http://localhost:11434/v1").unwrap(),
            "http://localhost:11434/v1"
        );
        assert!(normalize_base_url("http://example.com/v1").is_err());
        assert!(normalize_base_url("https://user:pw@example.com").is_err());
        assert!(normalize_base_url("https://example.com/v1?x=1").is_err());
        assert!(normalize_base_url("not a url").is_err());
        assert_eq!(
            provider_base_url(
                Provider::Openai,
                "https://api.openai.com/v1/chat/completions"
            )
            .unwrap(),
            "https://api.openai.com/v1"
        );
        assert_eq!(
            provider_base_url(Provider::Openai, "https://api.openai.com/").unwrap(),
            "https://api.openai.com/v1"
        );
        assert_eq!(
            provider_base_url(Provider::Gemini, "").unwrap(),
            "https://generativelanguage.googleapis.com/v1beta"
        );
    }

    #[test]
    fn api_keys_are_cleaned() {
        assert_eq!(clean_api_key("  \"Bearer sk-abc\" ").unwrap(), "sk-abc");
        assert_eq!(clean_api_key("'key'").unwrap(), "key");
        assert!(clean_api_key("sk a").is_err());
    }
}

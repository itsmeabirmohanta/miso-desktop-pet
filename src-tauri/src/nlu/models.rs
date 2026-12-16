//! Port of src/main/nlu/models.ts and configure.ts: model discovery, ranking
//! and draft-only verification of an AI setup.

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::cmp::Ordering;
use std::sync::LazyLock;
use std::time::Duration;
use tokio::time::Instant;

use super::input;
use super::transport::{HttpRequest, Transport, request_ai};
use crate::ai_config::{AiConfig, Provider, clean_api_key, provider_base_url};
use crate::error::{Failure, Result};

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AiModel {
    pub id: String,
    pub label: String,
}

/// Natural ("numeric") comparison like `localeCompare(…, { numeric: true })`.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    fn chunks(s: &str) -> Vec<(bool, String)> {
        let mut out: Vec<(bool, String)> = Vec::new();
        for c in s.chars() {
            let digit = c.is_ascii_digit();
            match out.last_mut() {
                Some((d, text)) if *d == digit => text.push(c),
                _ => out.push((digit, c.to_string())),
            }
        }
        out
    }
    let (x, y) = (chunks(a), chunks(b));
    for (p, q) in x.iter().zip(&y) {
        let ord = match (p.0, q.0) {
            (true, true) => {
                let (m, n) = (p.1.trim_start_matches('0'), q.1.trim_start_matches('0'));
                m.len().cmp(&n.len()).then_with(|| m.cmp(n))
            }
            _ => {
                p.1.to_lowercase()
                    .cmp(&q.1.to_lowercase())
                    .then_with(|| p.1.cmp(&q.1))
            }
        };
        if ord != Ordering::Equal {
            return ord;
        }
    }
    x.len().cmp(&y.len())
}

static UNSTABLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"preview|experimental|exp-|latest").unwrap());

pub fn rank_models(mut models: Vec<AiModel>, provider: Provider) -> Vec<AiModel> {
    let score = |id: &str| {
        let mut value = if UNSTABLE.is_match(id) { 0 } else { 30 };
        value += match provider {
            Provider::Gemini if id.contains("flash") => 100,
            Provider::Gemini if id.contains("pro") => 40,
            Provider::Anthropic if id.contains("haiku") => 100,
            Provider::Anthropic if id.contains("sonnet") => 80,
            Provider::Gemini | Provider::Anthropic => 0,
            _ if id.contains("mini") => 100,
            _ if id.contains("nano") => 70,
            _ => 0,
        };
        value
    };
    models.sort_by(|a, b| {
        score(&b.id)
            .cmp(&score(&a.id))
            .then_with(|| natural_cmp(&b.id, &a.id))
    });
    models
}

static EXCLUDED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)embed|image|tts|audio|realtime|transcrib|moderation|whisper|dall-e|sora|veo|live|deep-research").unwrap()
});
static OPENAI_CHAT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^(gpt-|chatgpt-|o\d)").unwrap());
static OPENAI_SKIP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)codex|(?:^|-)pro(?:-|$)").unwrap());
static BAD_ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\s\x00-\x1f]").unwrap());

fn auth_headers(provider: Provider, key: Option<&str>) -> Vec<(String, String)> {
    let key = key.unwrap_or("");
    match provider {
        Provider::Gemini => vec![("x-goog-api-key".into(), key.into())],
        Provider::Anthropic => vec![
            ("x-api-key".into(), key.into()),
            ("anthropic-version".into(), "2023-06-01".into()),
        ],
        _ if !key.is_empty() => vec![("Authorization".into(), format!("Bearer {key}"))],
        _ => vec![],
    }
}

pub async fn discover_models(
    config: &AiConfig,
    key: Option<&str>,
    transport: &dyn Transport,
) -> Result<Vec<AiModel>> {
    if config.key_required && key.is_none() {
        return Err(Failure::credential(format!(
            "Paste your {} API key first.",
            config.provider.label()
        )));
    }
    let base = provider_base_url(config.provider, &config.base_url)?;
    let mut models: Vec<AiModel> = Vec::new();
    let mut token = String::new();
    for _ in 0..20 {
        let mut url = url::Url::parse(&format!("{base}/models")).map_err(|_| {
            Failure::msg("Enter a valid API base URL, including https:// or http://localhost.")
        })?;
        {
            let mut q = url.query_pairs_mut();
            match config.provider {
                Provider::Gemini => {
                    q.append_pair("pageSize", "1000");
                    if !token.is_empty() {
                        q.append_pair("pageToken", &token);
                    }
                }
                Provider::Anthropic => {
                    q.append_pair("limit", "1000");
                    if !token.is_empty() {
                        q.append_pair("after_id", &token);
                    }
                }
                _ if !token.is_empty() => {
                    q.append_pair("after", &token);
                }
                _ => {}
            }
        }
        let mut url = url.to_string();
        if url.ends_with('?') {
            url.pop();
        }
        let request = HttpRequest {
            method: "GET",
            url,
            headers: auth_headers(config.provider, key),
            body: None,
        };
        let body = request_ai(
            request,
            config.provider,
            transport,
            Instant::now() + Duration::from_secs(20),
        )
        .await
        .map_err(|e| match e.ai_code() {
            Some("AI_NETWORK") => Failure::ai(
                "AI_NETWORK",
                "Could not load models. Check your network, API base URL, or local AI server.",
            ),
            _ => e,
        })?;
        let entries = if config.provider == Provider::Gemini {
            &body["models"]
        } else {
            &body["data"]
        };
        let Some(entries) = entries.as_array() else {
            return Err(Failure::ai(
                "AI_RESPONSE",
                "This endpoint does not provide a compatible model list. Enter a custom model ID instead.",
            ));
        };
        for entry in entries {
            let id = if config.provider == Provider::Gemini {
                entry["name"]
                    .as_str()
                    .map(|n| n.strip_prefix("models/").unwrap_or(n))
            } else {
                entry["id"].as_str()
            };
            let Some(id) = id.filter(|id| {
                !id.is_empty() && id.encode_utf16().count() <= 200 && !BAD_ID.is_match(id)
            }) else {
                continue;
            };
            if config.provider == Provider::Gemini
                && !entry["supportedGenerationMethods"]
                    .as_array()
                    .is_some_and(|m| m.iter().any(|v| v == "generateContent"))
            {
                continue;
            }
            if EXCLUDED.is_match(id) {
                continue;
            }
            if config.provider == Provider::Openai
                && (!OPENAI_CHAT.is_match(id) || OPENAI_SKIP.is_match(id))
            {
                continue;
            }
            if entry["lifecycle"] == "retired" {
                continue;
            }
            let name = entry
                .get("displayName")
                .or(entry.get("display_name"))
                .filter(|v| !v.is_null());
            let label = match name {
                None => id.to_string(),
                Some(Value::String(s)) => s.chars().take(200).collect(),
                Some(_) => id.to_string(),
            };
            match models.iter_mut().find(|m| m.id == id) {
                Some(m) => m.label = label,
                None => models.push(AiModel {
                    id: id.into(),
                    label,
                }),
            }
        }
        let next = if config.provider == Provider::Gemini {
            body["nextPageToken"].clone()
        } else if body["has_more"].as_bool() == Some(true) {
            match &body["last_id"] {
                Value::Null => entries
                    .last()
                    .map(|e| e["id"].clone())
                    .unwrap_or(Value::Null),
                v => v.clone(),
            }
        } else {
            Value::Null
        };
        let next_empty = next.is_null() || next == "" || next == false || next == 0;
        if next_empty {
            if models.is_empty() {
                return Err(Failure::ai(
                    "AI_MODEL",
                    "No text-chat models were returned for this key. Check model access or enter a custom model ID.",
                ));
            }
            return Ok(rank_models(models, config.provider));
        }
        match next.as_str() {
            Some(n) if n != token => token = n.to_string(),
            _ => {
                return Err(Failure::ai(
                    "AI_RESPONSE",
                    "The provider returned an invalid model-list page. Try a custom model ID.",
                ));
            }
        }
    }
    Err(Failure::ai(
        "AI_RESPONSE",
        "This provider’s model catalog is too large to load completely. Enter a custom model ID.",
    ))
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct AiSetupInput {
    pub provider: String,
    pub base_url: String,
    pub key_required: bool,
    pub api_key: Option<String>,
    pub model: Option<String>,
}

/// `aiSetupSchema.parse` (strict, bounded) then `setupConfig`.
pub fn setup_config(value: Value) -> Result<(AiConfig, Option<String>)> {
    let input: AiSetupInput = serde_json::from_value(value)
        .map_err(|_| Failure::msg("Check the AI settings and try again."))?;
    let len = |s: &str| s.encode_utf16().count();
    let provider = Provider::parse(&input.provider)
        .ok_or_else(|| Failure::msg("Check the AI settings and try again."))?;
    if len(&input.base_url) > 1000
        || input.api_key.as_deref().is_some_and(|k| len(k) > 1000)
        || input.model.as_deref().is_some_and(|m| len(m) > 200)
    {
        return Err(Failure::msg("Check the AI settings and try again."));
    }
    let model = input.model.as_deref().unwrap_or("").trim();
    let model = if provider == Provider::Gemini {
        model.strip_prefix("models/").unwrap_or(model)
    } else {
        model
    };
    Ok((
        AiConfig {
            provider,
            base_url: provider_base_url(provider, &input.base_url)?,
            key_required: if matches!(provider, Provider::Compatible | Provider::Ollama) {
                input.key_required
            } else {
                true
            },
            model: model.into(),
        },
        input.api_key,
    ))
}

/// `verifyAISetup`: test a draft; a failure never replaces a working setup.
pub async fn verify_ai_setup(
    config: AiConfig,
    api_key: Option<&str>,
    saved_key: Option<String>,
    transport: &dyn Transport,
) -> Result<(AiConfig, Option<String>)> {
    let key = match api_key.filter(|k| !k.is_empty()) {
        Some(k) => Some(clean_api_key(k)?),
        None => saved_key,
    };
    let automatic = config.model.is_empty() || config.model == "auto";
    let candidates: Vec<String> = if automatic {
        discover_models(&config, key.as_deref(), transport)
            .await?
            .into_iter()
            .take(3)
            .map(|m| m.id)
            .collect()
    } else {
        vec![config.model.clone()]
    };
    let mut failure = None;
    for model in candidates {
        let selected = AiConfig {
            model,
            ..config.clone()
        };
        let result = input::parse(
            &selected,
            key.as_deref(),
            transport,
            "Remind me to drink water tomorrow at 9am",
            None,
        )
        .await;
        let error = match result {
            Ok(intent)
                if intent.action == "create"
                    && intent.start.is_some()
                    && !intent.title.trim().is_empty()
                    && intent.clarification_needed.is_none()
                    && intent.confidence >= 0.8 =>
            {
                return Ok((selected, key));
            }
            Ok(_) => Failure::msg(
                "This model did not interpret the connection test correctly. Choose another model.",
            ),
            Err(e) => e,
        };
        if !automatic || matches!(error.ai_code(), Some("AI_ACCESS" | "AI_NETWORK")) {
            return Err(error);
        }
        failure = Some(error);
    }
    Err(failure.unwrap_or_else(|| {
        Failure::msg("No working model was found. Choose a different model or provider.")
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nlu::input::tests::response_for;
    use crate::nlu::transport::HttpResponse;
    use crate::nlu::transport::tests::Script;
    use serde_json::json;

    fn intent() -> Value {
        json!({ "action": "create", "category": "reminder", "title": "Drink water", "start": "2030-01-01T09:00:00Z",
            "all_day": false, "recurrence": null, "reminders_minutes_before": [0], "target_query": "",
            "changes": {}, "confidence": 0.99, "clarification_needed": null })
    }

    fn gemini() -> AiConfig {
        AiConfig {
            provider: Provider::Gemini,
            model: String::new(),
            base_url: Provider::Gemini.info().base_url.into(),
            key_required: true,
        }
    }

    fn ids(models: &[AiModel]) -> Vec<&str> {
        models.iter().map(|m| m.id.as_str()).collect()
    }

    // Ported from tests/ai-discovery.test.ts.
    #[tokio::test]
    async fn loads_every_gemini_page_with_header_auth() {
        let t = Script::new(|r, _| {
            assert_eq!(r.header("x-goog-api-key"), Some("test-key"));
            assert!(!r.url.contains("test-key"));
            Ok(HttpResponse::json(
                200,
                &if r.url.contains("pageToken=next") {
                    json!({ "models": [{ "name": "models/gemini-3-flash", "displayName": "Flash", "supportedGenerationMethods": ["generateContent"] }] })
                } else {
                    json!({ "models": [
                        { "name": "models/gemini-3-pro", "supportedGenerationMethods": ["generateContent"] },
                        { "name": "models/text-embedding", "supportedGenerationMethods": ["embedContent"] },
                        { "name": "models/gemini-3-image", "supportedGenerationMethods": ["generateContent"] }
                    ], "nextPageToken": "next" })
                },
            ))
        });
        let models = discover_models(&gemini(), Some("test-key"), &t)
            .await
            .unwrap();
        assert_eq!(ids(&models), vec!["gemini-3-flash", "gemini-3-pro"]);
        assert_eq!(models[0].label, "Flash");
        assert_eq!(t.count(), 2);
        assert!(t.request(0).url.contains("pageSize=1000"));
    }

    #[tokio::test]
    async fn paginates_anthropic_catalogs() {
        let t = Script::new(|r, _| {
            assert_eq!(r.header("anthropic-version"), Some("2023-06-01"));
            Ok(HttpResponse::json(
                200,
                &if r.url.contains("after_id=first") {
                    json!({ "data": [{ "id": "claude-haiku-new", "display_name": "Haiku" }], "has_more": false })
                } else {
                    json!({ "data": [{ "id": "first" }], "has_more": true, "last_id": "first" })
                },
            ))
        });
        let c = AiConfig {
            provider: Provider::Anthropic,
            base_url: Provider::Anthropic.info().base_url.into(),
            ..gemini()
        };
        let models = discover_models(&c, Some("test-key"), &t).await.unwrap();
        assert_eq!(models[0].id, "claude-haiku-new");
        assert_eq!(t.count(), 2);
    }

    #[tokio::test]
    async fn filters_openai_modalities_and_ranks_stable_efficient_models() {
        let t = Script::new(|_, _| {
            Ok(HttpResponse::json(
                200,
                &json!({ "data": [{ "id": "gpt-next-mini" }, { "id": "text-embedding-3-small" }, { "id": "gpt-image-1" },
                    { "id": "whisper-1" }, { "id": "gpt-next-codex" }, { "id": "gpt-5-pro" }, { "id": "bad id" }] }),
            ))
        });
        let c = AiConfig {
            provider: Provider::Openai,
            base_url: Provider::Openai.info().base_url.into(),
            ..gemini()
        };
        assert_eq!(
            ids(&discover_models(&c, Some("k"), &t).await.unwrap()),
            vec!["gpt-next-mini"]
        );
        let ranked = rank_models(
            vec![
                AiModel {
                    id: "gemini-4-flash-preview".into(),
                    label: "Preview".into(),
                },
                AiModel {
                    id: "gemini-3-flash".into(),
                    label: "Stable".into(),
                },
            ],
            Provider::Gemini,
        );
        assert_eq!(ranked[0].id, "gemini-3-flash");
        let ranked = rank_models(
            ["gpt-4.1-mini", "gpt-10-mini", "gpt-9-mini"]
                .iter()
                .map(|id| AiModel {
                    id: id.to_string(),
                    label: String::new(),
                })
                .collect(),
            Provider::Openai,
        );
        assert_eq!(
            ids(&ranked),
            vec!["gpt-10-mini", "gpt-9-mini", "gpt-4.1-mini"]
        );
    }

    #[tokio::test]
    async fn verifies_the_discovered_gemini_model_and_returns_the_draft() {
        let t = Script::new(|r, _| {
            if r.method == "GET" {
                return Ok(HttpResponse::json(
                    200,
                    &json!({ "models": [{ "name": "models/gemini-new-flash", "supportedGenerationMethods": ["generateContent"] }] }),
                ));
            }
            assert_eq!(
                r.url,
                format!(
                    "{}/models/gemini-new-flash:generateContent",
                    Provider::Gemini.info().base_url
                )
            );
            assert_eq!(r.header("x-goog-api-key"), Some("test-key"));
            Ok(HttpResponse::json(
                200,
                &response_for(Provider::Gemini, &intent()),
            ))
        });
        let (config, key) = setup_config(
            json!({ "provider": "gemini", "baseUrl": Provider::Gemini.info().base_url,
            "keyRequired": true, "apiKey": "Bearer test-key", "model": "auto" }),
        )
        .unwrap();
        let (config, key) = verify_ai_setup(config, key.as_deref(), None, &t)
            .await
            .unwrap();
        assert_eq!(config.model, "gemini-new-flash");
        assert_eq!(key.as_deref(), Some("test-key"));
        assert_eq!(t.count(), 2);
    }

    #[tokio::test]
    async fn tries_another_model_after_quota_or_timeout_but_stops_on_network_failure() {
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let c2 = calls.clone();
        let t = Script::new(move |r, _| {
            if r.method == "GET" {
                return Ok(HttpResponse::json(
                    200,
                    &json!({ "data": [{ "id": "new-mini" }, { "id": "old-mini" }] }),
                ));
            }
            let n = c2.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(if n == 0 {
                HttpResponse::json(429, &json!({ "error": { "message": "private" } }))
            } else {
                HttpResponse::json(200, &response_for(Provider::Compatible, &intent()))
            })
        });
        let (config, _) = setup_config(
            json!({ "provider": "compatible", "baseUrl": "https://example.test/v1",
            "keyRequired": false, "model": "auto" }),
        )
        .unwrap();
        let (config, _) = verify_ai_setup(config, None, None, &t).await.unwrap();
        // Ranked descending, old-mini is tried first and hits its quota.
        assert_eq!(config.model, "new-mini");
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);

        let t = Script::new(|r, _| {
            if r.method == "GET" {
                return Ok(HttpResponse::json(
                    200,
                    &json!({ "data": [{ "id": "a-mini" }, { "id": "b-mini" }] }),
                ));
            }
            Err(())
        });
        let (config, _) = setup_config(
            json!({ "provider": "compatible", "baseUrl": "https://example.test/v1",
            "keyRequired": false, "model": "auto" }),
        )
        .unwrap();
        let e = verify_ai_setup(config, None, None, &t).await.unwrap_err();
        assert_eq!(e.ai_code(), Some("AI_NETWORK"));
        assert_eq!(t.count(), 2);
    }

    #[tokio::test]
    async fn tests_a_custom_model_without_a_model_list_and_rejects_wrong_answers() {
        let t = Script::new(|r, _| {
            assert_eq!(r.url, "http://localhost:11434/v1/chat/completions");
            assert!(r.header("Authorization").is_none());
            Ok(HttpResponse::json(
                200,
                &response_for(Provider::Ollama, &intent()),
            ))
        });
        let (config, _) = setup_config(
            json!({ "provider": "ollama", "baseUrl": "http://localhost:11434/v1",
            "keyRequired": false, "model": "local-model" }),
        )
        .unwrap();
        verify_ai_setup(config.clone(), None, None, &t)
            .await
            .unwrap();
        assert_eq!(t.count(), 1);
        let wrong = Script::new(|_, _| {
            let mut i = intent();
            i["action"] = json!("query");
            Ok(HttpResponse::json(200, &response_for(Provider::Ollama, &i)))
        });
        let e = verify_ai_setup(config, None, None, &wrong)
            .await
            .unwrap_err();
        assert!(e.user_message().contains("did not interpret"));
    }

    #[tokio::test]
    async fn never_follows_redirects_and_reports_network_failures_plainly() {
        let t = Script::new(|_, _| Err(()));
        let e = discover_models(&gemini(), Some("test-key"), &t)
            .await
            .unwrap_err();
        assert!(e.user_message().contains("Could not load models"));
    }

    #[test]
    fn setup_input_is_strict() {
        assert!(
            setup_config(
                json!({ "provider": "gemini", "baseUrl": "", "keyRequired": true, "extra": 1 })
            )
            .is_err()
        );
        assert!(
            setup_config(json!({ "provider": "evil", "baseUrl": "", "keyRequired": true }))
                .is_err()
        );
        let (c, _) = setup_config(json!({ "provider": "openai", "baseUrl": "", "keyRequired": false, "model": " gpt-x " })).unwrap();
        assert!(c.key_required);
        assert_eq!(c.model, "gpt-x");
        let (c, _) = setup_config(json!({ "provider": "gemini", "baseUrl": "", "keyRequired": true, "model": "models/g-1" })).unwrap();
        assert_eq!(c.model, "g-1");
    }
}

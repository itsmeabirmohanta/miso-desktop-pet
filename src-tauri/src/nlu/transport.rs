//! Port of src/main/nlu/request.ts and errors.ts: one AI HTTP request with
//! bounded retries for temporary outages and safe error classification.
//! Calendar writes never pass through here.

use async_trait::async_trait;
use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;
use std::time::Duration;
use tokio::time::Instant;

use crate::ai_config::Provider;
use crate::error::{Failure, Result};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct HttpRequest {
    pub method: &'static str,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
}

impl HttpRequest {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
    pub fn json(&self) -> Value {
        self.body
            .as_deref()
            .and_then(|b| serde_json::from_str(b).ok())
            .unwrap_or(Value::Null)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    pub fn json(status: u16, body: &Value) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: body.to_string().into_bytes(),
        }
    }
    pub fn with_header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
    fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

/// `fetch` with `redirect: "error"`. `Err(())` is a transport failure whose
/// details are deliberately dropped.
#[async_trait]
pub trait Transport: Send + Sync {
    async fn send(&self, request: HttpRequest) -> std::result::Result<HttpResponse, ()>;
}

pub struct ReqwestTransport {
    client: reqwest::Client,
}

impl Default for ReqwestTransport {
    fn default() -> Self {
        Self {
            client: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .user_agent("MISO desktop")
                .build()
                .expect("HTTP client"),
        }
    }
}

#[async_trait]
impl Transport for ReqwestTransport {
    async fn send(&self, request: HttpRequest) -> std::result::Result<HttpResponse, ()> {
        let method = reqwest::Method::from_bytes(request.method.as_bytes()).map_err(|_| ())?;
        let mut builder = self.client.request(method, &request.url);
        for (k, v) in &request.headers {
            builder = builder.header(k, v);
        }
        if let Some(body) = request.body {
            builder = builder.body(body);
        }
        let response = builder.send().await.map_err(|_| ())?;
        // Never follow a redirect with credentials.
        if response.status().is_redirection() {
            return Err(());
        }
        let status = response.status().as_u16();
        let headers = response
            .headers()
            .iter()
            .filter_map(|(k, v)| v.to_str().ok().map(|v| (k.to_string(), v.to_string())))
            .collect();
        let body = response.bytes().await.map_err(|_| ())?.to_vec();
        Ok(HttpResponse {
            status,
            headers,
            body,
        })
    }
}

macro_rules! re {
    ($e:expr) => {{
        static R: LazyLock<Regex> = LazyLock::new(|| Regex::new($e).unwrap());
        &*R
    }};
}

/// `readAIResponse`: the JSON body of a success, or a classified error that
/// never echoes remote text.
pub fn read_ai_response(response: &HttpResponse, provider: Provider) -> Result<Value> {
    let body: Option<Value> = serde_json::from_slice(&response.body).ok();
    if response.ok() {
        return match body {
            None => Err(Failure::ai(
                "AI_RESPONSE",
                "The AI endpoint did not return JSON. Check its API base URL.",
            )),
            Some(Value::Object(o)) => Ok(Value::Object(o)),
            Some(_) => Err(Failure::ai(
                "AI_RESPONSE",
                "The AI endpoint returned an incompatible response. Check the API base URL.",
            )),
        };
    }
    let body = body.unwrap_or(Value::Null);
    let error = &body["error"];
    let status = response.status;
    let reasons: Vec<&str> = error["details"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|d| d["reason"].as_str())
        .collect();
    if provider == Provider::Gemini
        && reasons
            .iter()
            .any(|r| re!(r"API_KEY_(?:HTTP_REFERRER|IP_ADDRESS|SERVICE)_BLOCKED").is_match(r))
    {
        return Err(Failure::credential(
            "Gemini rejected this key’s restrictions. In Google AI Studio / Google Cloud, allow the Generative Language API and a desktop client (website-referrer restrictions do not work for MISO).",
        ));
    }
    if reasons.contains(&"API_KEY_INVALID") || status == 401 {
        return Err(Failure::credential(
            "Your AI service rejected access. Check that this is the selected provider’s API key, not a chat subscription or OAuth client secret.",
        ));
    }
    if status == 403 {
        return Err(Failure::credential(if provider == Provider::Gemini {
            "Gemini denied access. Check the key’s project permissions, API restrictions, supported region and Generative Language API access. The key may be valid but restricted."
        } else {
            "This provider denied access. Check the key’s model permissions, project access and account eligibility."
        }));
    }
    if status == 429 {
        return Err(Failure::ai(
            "AI_QUOTA",
            "Your AI service is rate limited or its quota is exhausted. Check your project’s quota/billing or wait and retry. This does not mean the key is invalid.",
        ));
    }
    let name = provider.label();
    // Match a small set of known diagnostics internally; never echo remote text.
    let message: String = error["message"]
        .as_str()
        .unwrap_or("")
        .chars()
        .take(12000)
        .collect::<String>()
        .to_lowercase();
    let kind = error["type"].as_str().unwrap_or("");
    let code = error["code"].as_str().unwrap_or("");
    if status == 402
        || code == "insufficient_quota"
        || kind == "billing_error"
        || (status == 400 && re!(r"billing|credit balance|spend limit").is_match(&message))
    {
        return Err(Failure::ai(
            "AI_BILLING",
            format!(
                "{name} requires API credits or billing access. Check the provider account's billing and spending limits."
            ),
        ));
    }
    if [408, 500, 502, 503, 504, 529].contains(&status) {
        return Err(Failure::ai(
            "AI_UNAVAILABLE",
            format!(
                "{name} is temporarily unavailable or overloaded (HTTP {status}). Retry shortly or choose another available model."
            ),
        ));
    }
    if status == 400 || status == 422 {
        if re!(r"thinking.?config|thinking.?budget|thinking.?level").is_match(&message) {
            return Err(Failure::ai(
                "AI_THINKING",
                format!("{name} rejected the thinking settings for this model."),
            ));
        }
        if re!(r"response.?json.?schema|response.?schema|structured.?output|json.?schema")
            .is_match(&message)
        {
            return Err(Failure::ai(
                "AI_SCHEMA",
                format!(
                    "{name} rejected structured JSON output for this model (HTTP {status}). Choose a text model with JSON support."
                ),
            ));
        }
        if re!(r"response.?mime.?type|json.?mode|json_object").is_match(&message) {
            return Err(Failure::ai(
                "AI_JSON_MODE",
                format!(
                    "{name} rejected JSON response mode (HTTP {status}). Choose another text model."
                ),
            ));
        }
        if re!(r"system.?instruction|(?:system|developer).{0,40}(?:not supported|unsupported)|unsupported.{0,40}(?:system|developer)|messages\[0\]\.role")
            .is_match(&message)
        {
            return Err(Failure::ai(
                "AI_ROLE",
                format!("{name} does not support this instruction message format (HTTP {status}). Choose a compatible text model."),
            ));
        }
        if code == "context_length_exceeded"
            || re!(r"context (?:length|window)|too many tokens").is_match(&message)
        {
            return Err(Failure::ai(
                "AI_CONTEXT",
                format!(
                    "{name} could not fit the command in this model's context. Shorten it or choose a model with a larger context window."
                ),
            ));
        }
        return Err(Failure::ai(
            "AI_REQUEST",
            format!(
                "{name} rejected the request format (HTTP {status}). Check that the selected model supports this API, refresh the model list, and check the API base URL."
            ),
        ));
    }
    if status == 404 {
        return Err(Failure::ai(
            "AI_MODEL",
            "This model or API endpoint is unavailable. Refresh the model list, use Automatic, or check the base URL.",
        ));
    }
    Err(Failure::ai(
        "AI_REQUEST",
        format!(
            "The AI service could not accept this request ({status}). Check the provider, model and API endpoint."
        ),
    ))
}

fn timeout_error(provider: Provider) -> Failure {
    Failure::ai(
        "AI_TIMEOUT",
        if provider == Provider::Gemini {
            "Gemini did not respond before the time limit. Retry, or select Automatic or an available Flash model in AI settings."
        } else {
            "Your AI service did not respond in time. Retry or choose a faster model."
        },
    )
}

fn retry_after_ms(value: &str) -> Option<f64> {
    if re!(r"^\d+(?:\.\d+)?$").is_match(value) {
        return value.parse::<f64>().ok().map(|s| s * 1000.0);
    }
    chrono::DateTime::parse_from_rfc2822(value)
        .ok()
        .map(|d| (d.timestamp_millis() - crate::time::now_millis()) as f64)
}

/// `requestAI`: one deadline spans every attempt; at most two retries, only
/// for temporary unavailability, never sooner than the server asked.
pub async fn request_ai(
    request: HttpRequest,
    provider: Provider,
    transport: &dyn Transport,
    deadline: Instant,
) -> Result<Value> {
    let mut attempt = 0i32;
    loop {
        if Instant::now() >= deadline {
            return Err(timeout_error(provider));
        }
        let response = match tokio::time::timeout_at(deadline, transport.send(request.clone()))
            .await
        {
            Err(_) => return Err(timeout_error(provider)),
            Ok(Err(())) if Instant::now() >= deadline => return Err(timeout_error(provider)),
            Ok(Err(())) => {
                return Err(Failure::ai(
                    "AI_NETWORK",
                    "Could not reach your AI service. Check the API base URL, network or local server, then retry.",
                ));
            }
            Ok(Ok(r)) => r,
        };
        let error = match read_ai_response(&response, provider) {
            Ok(v) => return Ok(v),
            Err(e) => e,
        };
        if error.ai_code() != Some("AI_UNAVAILABLE")
            || attempt >= 2
            || response.header("x-should-retry") == Some("false")
        {
            return Err(error);
        }
        let retry_after = response.header("retry-after").and_then(retry_after_ms);
        // Do not retry sooner than requested, or keep setup waiting for a long cooldown.
        if retry_after.is_some_and(|ms| ms > 5000.0) {
            return Err(error);
        }
        let wait = match retry_after {
            Some(ms) => ms.max(0.0),
            None => 500.0 * 2f64.powi(attempt) + (rand::random::<f64>() * 100.0).floor(),
        };
        let wake = Instant::now() + Duration::from_millis(wait as u64);
        if wake > deadline {
            tokio::time::sleep_until(deadline).await;
            return Err(timeout_error(provider));
        }
        tokio::time::sleep_until(wake).await;
        attempt += 1;
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Mutex;

    type Handler =
        Box<dyn Fn(&HttpRequest, usize) -> std::result::Result<HttpResponse, ()> + Send + Sync>;

    /// A scripted transport recording every request (the vitest `fetcher` mock).
    pub struct Script {
        pub requests: Mutex<Vec<HttpRequest>>,
        handler: Handler,
        pub latency: Duration,
    }

    impl Script {
        pub fn new(
            handler: impl Fn(&HttpRequest, usize) -> std::result::Result<HttpResponse, ()>
            + Send
            + Sync
            + 'static,
        ) -> Self {
            Self {
                requests: Mutex::new(Vec::new()),
                handler: Box::new(handler),
                latency: Duration::ZERO,
            }
        }
        pub fn count(&self) -> usize {
            self.requests.lock().unwrap().len()
        }
        pub fn request(&self, i: usize) -> HttpRequest {
            self.requests.lock().unwrap()[i].clone()
        }
    }

    #[async_trait]
    impl Transport for Script {
        async fn send(&self, request: HttpRequest) -> std::result::Result<HttpResponse, ()> {
            let n = {
                let mut r = self.requests.lock().unwrap();
                r.push(request.clone());
                r.len()
            };
            if !self.latency.is_zero() {
                tokio::time::sleep(self.latency).await;
            }
            (self.handler)(&request, n)
        }
    }

    pub const LEAK: &str = "PRIVATE_KEY_TOKEN_URL_MUST_NOT_LEAK";

    fn error_response(status: u16) -> HttpResponse {
        HttpResponse::json(status, &json!({ "error": { "message": LEAK } }))
    }

    fn get(url: &str) -> HttpRequest {
        HttpRequest {
            method: "GET",
            url: url.into(),
            ..Default::default()
        }
    }

    fn far() -> Instant {
        Instant::now() + Duration::from_secs(45)
    }

    // Ported from tests/ai-request.test.ts.
    #[tokio::test(start_paused = true)]
    async fn stops_after_two_retries_without_upstream_details() {
        let t = Script::new(|_, _| Ok(error_response(503).with_header("retry-after", "0")));
        let e = request_ai(get("https://example.test/v1"), Provider::Openai, &t, far())
            .await
            .unwrap_err();
        assert_eq!(e.ai_code(), Some("AI_UNAVAILABLE"));
        assert!(
            e.user_message().contains("temporarily unavailable")
                && e.user_message().contains("503")
        );
        assert!(!e.user_message().contains(LEAK));
        assert_eq!(t.count(), 3);
    }

    #[tokio::test(start_paused = true)]
    async fn does_not_retry_client_errors() {
        for status in [400, 401, 402, 403, 404, 422, 429] {
            let t = Script::new(move |_, _| Ok(error_response(status)));
            let e = request_ai(
                get("https://example.test/v1"),
                Provider::Anthropic,
                &t,
                far(),
            )
            .await
            .unwrap_err();
            assert!(e.ai_code().is_some(), "{status}");
            assert_eq!(t.count(), 1, "{status}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn respects_long_cooldowns_and_explicit_no_retry() {
        for (k, v) in [("retry-after", "60"), ("x-should-retry", "false")] {
            let t = Script::new(move |_, _| Ok(error_response(503).with_header(k, v)));
            let e = request_ai(get("https://example.test/v1"), Provider::Gemini, &t, far())
                .await
                .unwrap_err();
            assert_eq!(e.ai_code(), Some("AI_UNAVAILABLE"));
            assert_eq!(t.count(), 1);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn honors_backoff_between_attempts() {
        let t = Script::new(|_, n| {
            Ok(if n == 1 {
                error_response(503)
            } else {
                HttpResponse::json(200, &json!({ "data": [] }))
            })
        });
        let start = Instant::now();
        let v = request_ai(get("https://example.test/v1"), Provider::Openai, &t, far())
            .await
            .unwrap();
        assert_eq!(v, json!({ "data": [] }));
        assert_eq!(t.count(), 2);
        let waited = Instant::now() - start;
        assert!(
            waited >= Duration::from_millis(500) && waited < Duration::from_millis(600),
            "{waited:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn deadline_cancels_a_pending_retry_and_a_slow_body() {
        let t = Script::new(|_, _| Ok(error_response(503)));
        let e = request_ai(
            get("https://example.test/v1"),
            Provider::Openai,
            &t,
            Instant::now() + Duration::from_millis(100),
        )
        .await
        .unwrap_err();
        assert_eq!(e.ai_code(), Some("AI_TIMEOUT"));
        assert_eq!(t.count(), 1);
        let mut slow = Script::new(|_, _| Ok(HttpResponse::json(200, &json!({}))));
        slow.latency = Duration::from_secs(10);
        let e = request_ai(
            get("https://example.test/v1"),
            Provider::Gemini,
            &slow,
            Instant::now() + Duration::from_secs(1),
        )
        .await
        .unwrap_err();
        assert_eq!(e.ai_code(), Some("AI_TIMEOUT"));
        assert!(e.user_message().starts_with("Gemini did not respond"));
        assert!(!e.user_message().contains(LEAK));
    }

    #[test]
    fn classifies_errors_without_echoing_details() {
        for (status, diagnostic, code) in [
            (400, "thinkingLevel is not supported", "AI_THINKING"),
            (400, "Unknown name responseJsonSchema", "AI_SCHEMA"),
            (400, "responseMimeType is not supported", "AI_JSON_MODE"),
            (400, "systemInstruction is not supported", "AI_ROLE"),
            (400, "organization spend limit exceeded", "AI_BILLING"),
            (400, "maximum context length exceeded", "AI_CONTEXT"),
            (503, "overloaded", "AI_UNAVAILABLE"),
            (404, "x", "AI_MODEL"),
            (418, "x", "AI_REQUEST"),
        ] {
            let r = HttpResponse::json(
                status,
                &json!({ "error": { "message": format!("{diagnostic}: {LEAK}") } }),
            );
            let e = read_ai_response(&r, Provider::Gemini).unwrap_err();
            assert_eq!(e.ai_code(), Some(code), "{diagnostic}");
            assert!(!e.user_message().contains(LEAK));
        }
        let not_json = HttpResponse {
            status: 200,
            headers: vec![],
            body: b"<html>".to_vec(),
        };
        assert_eq!(
            read_ai_response(&not_json, Provider::Openai)
                .unwrap_err()
                .ai_code(),
            Some("AI_RESPONSE")
        );
        let array = HttpResponse::json(200, &json!([]));
        assert_eq!(
            read_ai_response(&array, Provider::Openai)
                .unwrap_err()
                .ai_code(),
            Some("AI_RESPONSE")
        );
    }

    // Ported from tests/ai-discovery.test.ts ("Gemini error reporting").
    #[test]
    fn gemini_reasons_are_classified_without_leaking() {
        for (status, reason, expected, credential) in [
            (400, "API_KEY_INVALID", "rejected access", true),
            (403, "API_KEY_HTTP_REFERRER_BLOCKED", "restrictions", true),
            (403, "PERMISSION_DENIED", "permissions", true),
            (429, "RESOURCE_EXHAUSTED", "quota", false),
        ] {
            let r = HttpResponse::json(
                status,
                &json!({ "error": { "message": "SECRET_KEY_MUST_NOT_LEAK", "details": [{ "reason": reason }] } }),
            );
            let e = read_ai_response(&r, Provider::Gemini).unwrap_err();
            assert!(e.user_message().contains(expected), "{reason}");
            assert!(!e.user_message().contains("SECRET_KEY_MUST_NOT_LEAK"));
            assert_eq!(e.is_credential(), credential);
        }
    }
}

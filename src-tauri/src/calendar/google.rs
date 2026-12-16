//! Google OAuth (src/main/calendar/auth.ts) and the Calendar REST provider
//! (src/main/calendar/google.ts), on reqwest with rustls.

use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::{
    CalendarInfo, CalendarProvider, Event, EventList, ListOptions, retry_read, sleep, with_fields,
};
use crate::error::{Failure, GoogleError, Result, sign_in_error};

pub const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
pub const AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
pub const REVOKE_URL: &str = "https://oauth2.googleapis.com/revoke";
pub const API_BASE: &str = "https://www.googleapis.com/calendar/v3";
pub const SCOPES: [&str; 5] = [
    "openid",
    "email",
    "https://www.googleapis.com/auth/calendar.app.created",
    "https://www.googleapis.com/auth/calendar.events",
    "https://www.googleapis.com/auth/calendar.calendarlist.readonly",
];

fn calendar_name(category: &str) -> &'static str {
    match category {
        "date" => "Pet: Birthdays and Dates",
        "reminder" => "Pet: Reminders",
        _ => "Pet: Tasks",
    }
}

/// JavaScript `encodeURIComponent`.
pub fn encode_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// JavaScript `decodeURIComponent`; `None` for malformed escapes or UTF-8.
pub fn decode_component(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

pub fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("MISO desktop")
        .build()
        .expect("HTTP client")
}

/// Turn a Google error response into a `Failure` without keeping remote text.
pub async fn google_failure(response: reqwest::Response) -> Failure {
    let status = response.status().as_u16();
    let body: Value = response.json().await.unwrap_or(Value::Null);
    let error = &body["error"];
    let mut g = GoogleError {
        status: Some(status),
        ..Default::default()
    };
    if let Some(code) = error.as_str() {
        g.error_code = Some(code.to_string());
    } else {
        g.reasons = error["errors"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|e| e["reason"].as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        g.remote_status = error["status"].as_str().map(String::from);
    }
    Failure::Google(g)
}

fn network(_: reqwest::Error) -> Failure {
    Failure::Network
}

#[derive(Clone)]
pub struct OAuthClient {
    pub client_id: String,
    pub client_secret: Option<String>,
    pub token_url: String,
}

impl OAuthClient {
    pub fn new(client_id: &str, client_secret: Option<String>) -> Self {
        Self {
            client_id: client_id.into(),
            client_secret: client_secret.filter(|s| !s.is_empty()),
            token_url: TOKEN_URL.into(),
        }
    }
    fn form(&self, mut fields: Vec<(&'static str, String)>) -> Vec<(&'static str, String)> {
        fields.push(("client_id", self.client_id.clone()));
        if let Some(secret) = &self.client_secret {
            fields.push(("client_secret", secret.clone()));
        }
        fields
    }
}

type TokenCallback = Box<dyn Fn(&str) + Send + Sync>;

/// A refresh token plus a cached access token (`makeAuth`).
pub struct GoogleAuth {
    oauth: OAuthClient,
    refresh_token: Mutex<Option<String>>,
    access: tokio::sync::Mutex<Option<(String, Instant)>>,
    on_refresh_token: Mutex<Option<TokenCallback>>,
    http: reqwest::Client,
}

impl GoogleAuth {
    pub fn new(
        oauth: OAuthClient,
        refresh_token: Option<String>,
        on_refresh_token: Option<TokenCallback>,
    ) -> Self {
        Self {
            oauth,
            refresh_token: Mutex::new(refresh_token.filter(|t| !t.is_empty())),
            access: tokio::sync::Mutex::new(None),
            on_refresh_token: Mutex::new(on_refresh_token),
            http: http_client(),
        }
    }

    fn with_access(self, token: String, expires_in: u64) -> Self {
        *self.access.try_lock().expect("new auth") =
            Some((token, Instant::now() + Duration::from_secs(expires_in)));
        self
    }

    /// Persist rotated refresh tokens (the caller checks the account still exists).
    pub fn set_on_refresh_token(&self, callback: TokenCallback) {
        *self.on_refresh_token.lock().unwrap() = Some(callback);
    }

    pub fn refresh_token(&self) -> Option<String> {
        self.refresh_token.lock().unwrap().clone()
    }

    async fn access_token(&self, force: bool) -> Result<String> {
        let mut access = self.access.lock().await;
        if !force {
            if let Some((token, expiry)) = access.as_ref() {
                if *expiry > Instant::now() + Duration::from_secs(60) {
                    return Ok(token.clone());
                }
            }
        }
        let Some(refresh) = self.refresh_token() else {
            return Err(Failure::Google(GoogleError {
                status: Some(401),
                error_code: Some("invalid_grant".into()),
                ..Default::default()
            }));
        };
        let response = self
            .http
            .post(&self.oauth.token_url)
            .form(&self.oauth.form(vec![
                ("grant_type", "refresh_token".into()),
                ("refresh_token", refresh),
            ]))
            .send()
            .await
            .map_err(network)?;
        if !response.status().is_success() {
            return Err(google_failure(response).await);
        }
        let body: Value = response.json().await.map_err(network)?;
        let token = body["access_token"]
            .as_str()
            .ok_or(Failure::Network)?
            .to_string();
        let lifetime = body["expires_in"].as_u64().unwrap_or(3600);
        if let Some(rotated) = body["refresh_token"].as_str() {
            *self.refresh_token.lock().unwrap() = Some(rotated.to_string());
            if let Some(callback) = self.on_refresh_token.lock().unwrap().as_ref() {
                callback(rotated);
            }
        }
        *access = Some((
            token.clone(),
            Instant::now() + Duration::from_secs(lifetime),
        ));
        Ok(token)
    }

    /// Send an authorized request; refresh once on 401 like google-auth-library.
    async fn send(
        &self,
        build: impl Fn(&str) -> reqwest::RequestBuilder,
    ) -> Result<reqwest::Response> {
        let mut forced = false;
        loop {
            let token = self.access_token(forced).await?;
            let response = build(&token).send().await.map_err(network)?;
            if response.status().as_u16() == 401 && !forced {
                forced = true;
                continue;
            }
            if !response.status().is_success() {
                return Err(google_failure(response).await);
            }
            return Ok(response);
        }
    }

    /// Revoke the saved refresh token (bounded to 10 s).
    pub async fn revoke(&self) -> Result<()> {
        let token = self
            .refresh_token()
            .ok_or_else(|| Failure::msg("No saved Google token to revoke."))?;
        let response = self
            .http
            .post(REVOKE_URL)
            .timeout(Duration::from_secs(10))
            .form(&[("token", token)])
            .send()
            .await
            .map_err(network)?;
        if !response.status().is_success() {
            return Err(google_failure(response).await);
        }
        Ok(())
    }
}

pub struct GoogleProvider {
    auth: Arc<GoogleAuth>,
    api: String,
}

impl GoogleProvider {
    pub fn new(auth: Arc<GoogleAuth>) -> Self {
        Self {
            auth,
            api: API_BASE.into(),
        }
    }

    fn url(&self, parts: &[&str]) -> String {
        let mut url = self.api.clone();
        for p in parts {
            url.push('/');
            url.push_str(&encode_component(p));
        }
        url
    }

    async fn get_json(&self, url: &str, query: &[(&str, String)]) -> Result<Value> {
        retry_read(
            || async {
                let response = self
                    .auth
                    .send(|t| self.auth.http.get(url).bearer_auth(t).query(query))
                    .await?;
                response.json::<Value>().await.map_err(network)
            },
            sleep,
        )
        .await
    }
}

fn if_match(builder: reqwest::RequestBuilder, etag: Option<&str>) -> reqwest::RequestBuilder {
    match etag {
        Some(e) => builder.header("If-Match", e),
        None => builder,
    }
}

#[async_trait]
impl CalendarProvider for GoogleProvider {
    async fn list_calendars(&self) -> Result<Vec<CalendarInfo>> {
        let mut result = Vec::new();
        let mut page: Option<String> = None;
        loop {
            let mut query = vec![("maxResults", "250".to_string())];
            if let Some(p) = &page {
                query.push(("pageToken", p.clone()));
            }
            let data = self
                .get_json(&format!("{}/users/me/calendarList", self.api), &query)
                .await?;
            for c in data["items"].as_array().into_iter().flatten() {
                let (Some(id), role) = (
                    c["id"].as_str(),
                    c["accessRole"].as_str().unwrap_or("reader"),
                ) else {
                    continue;
                };
                if role == "freeBusyReader" || role == "none" {
                    continue;
                }
                result.push(CalendarInfo {
                    id: id.into(),
                    title: c["summaryOverride"]
                        .as_str()
                        .or(c["summary"].as_str())
                        .unwrap_or("Untitled")
                        .into(),
                    role: role.into(),
                    primary: Some(c["primary"].as_bool().unwrap_or(false)),
                    time_zone: c["timeZone"].as_str().unwrap_or("UTC").into(),
                    default_offsets: c["defaultReminders"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|r| r["method"] == "popup")
                        .map(|r| r["minutes"].as_f64().unwrap_or(0.0))
                        .collect(),
                    account_id: None,
                    account_email: None,
                });
            }
            page = data["nextPageToken"].as_str().map(String::from);
            if page.is_none() {
                return Ok(result);
            }
        }
    }

    async fn ensure_calendar(&self, category: &str, time_zone: &str) -> Result<String> {
        let name = calendar_name(category);
        if let Some(existing) = self
            .list_calendars()
            .await?
            .into_iter()
            .find(|c| c.title == name && c.role == "owner")
        {
            return Ok(existing.id);
        }
        let body = json!({ "summary": name, "timeZone": time_zone, "description": "MISO desktop companion" });
        let url = format!("{}/calendars", self.api);
        let response = self
            .auth
            .send(|t| self.auth.http.post(&url).bearer_auth(t).json(&body))
            .await?;
        let data: Value = response.json().await.map_err(network)?;
        data["id"]
            .as_str()
            .map(String::from)
            .ok_or_else(|| Failure::msg("Google did not return a calendar ID."))
    }

    async fn list_events(&self, calendar_id: &str, options: ListOptions) -> Result<EventList> {
        let url = format!("{}/events", self.url(&["calendars", calendar_id]));
        let mut items = Vec::new();
        let mut page: Option<String> = None;
        loop {
            let mut query = vec![
                ("maxResults", "2500".to_string()),
                ("singleEvents", options.single_events.to_string()),
                ("showDeleted", "true".to_string()),
            ];
            if let Some(p) = &page {
                query.push(("pageToken", p.clone()));
            }
            if let Some(token) = &options.sync_token {
                query.push(("syncToken", token.clone()));
            } else {
                for (k, v) in [
                    ("timeMin", &options.time_min),
                    ("timeMax", &options.time_max),
                    ("q", &options.query),
                ] {
                    if let Some(v) = v {
                        query.push((k, v.clone()));
                    }
                }
                if options.single_events {
                    query.push(("orderBy", "startTime".into()));
                }
            }
            let data = self.get_json(&url, &query).await?;
            items.extend(
                data["items"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|e| with_fields(e, &[("calendarId", json!(calendar_id))])),
            );
            page = data["nextPageToken"].as_str().map(String::from);
            if page.is_none() {
                return Ok(EventList {
                    items,
                    next_sync_token: data["nextSyncToken"].as_str().map(String::from),
                });
            }
        }
    }

    async fn get_event(&self, calendar_id: &str, id: &str) -> Result<Event> {
        let data = self
            .get_json(&self.url(&["calendars", calendar_id, "events", id]), &[])
            .await?;
        Ok(with_fields(&data, &[("calendarId", json!(calendar_id))]))
    }

    async fn create_event(&self, calendar_id: &str, event: Value) -> Result<Event> {
        let url = format!("{}/events", self.url(&["calendars", calendar_id]));
        let response = self
            .auth
            .send(|t| self.auth.http.post(&url).bearer_auth(t).json(&event))
            .await?;
        let data: Value = response.json().await.map_err(network)?;
        Ok(with_fields(&data, &[("calendarId", json!(calendar_id))]))
    }

    async fn update_event(
        &self,
        calendar_id: &str,
        id: &str,
        patch: Value,
        etag: Option<&str>,
    ) -> Result<Event> {
        let url = self.url(&["calendars", calendar_id, "events", id]);
        let response = self
            .auth
            .send(|t| if_match(self.auth.http.patch(&url).bearer_auth(t).json(&patch), etag))
            .await?;
        let data: Value = response.json().await.map_err(network)?;
        Ok(with_fields(&data, &[("calendarId", json!(calendar_id))]))
    }

    async fn delete_event(&self, calendar_id: &str, id: &str, etag: Option<&str>) -> Result<()> {
        let url = self.url(&["calendars", calendar_id, "events", id]);
        self.auth
            .send(|t| if_match(self.auth.http.delete(&url).bearer_auth(t), etag))
            .await?;
        Ok(())
    }
}

pub struct SignedIn {
    pub auth: Arc<GoogleAuth>,
    pub id: String,
    pub email: String,
    pub refresh_token: String,
}

fn random_b64(bytes: usize) -> String {
    let data: Vec<u8> = (0..bytes).map(|_| rand::random::<u8>()).collect();
    URL_SAFE_NO_PAD.encode(data)
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Claims from an ID token received directly from Google's token endpoint
/// over TLS (OpenID Connect Core 3.1.3.7: the TLS server validation stands
/// in for the signature check). Issuer, audience and expiry are checked.
fn id_token_claims(id_token: &str, client_id: &str) -> Option<(String, String)> {
    let payload = id_token.split('.').nth(1)?;
    let claims: Value =
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).ok()?)
            .ok()?;
    let iss = claims["iss"].as_str()?;
    let aud_ok = claims["aud"].as_str() == Some(client_id)
        || claims["aud"]
            .as_array()
            .is_some_and(|a| a.iter().any(|v| v.as_str() == Some(client_id)));
    let fresh = claims["exp"].as_i64()? * 1000 > crate::time::now_millis();
    let verified = claims["email_verified"].as_bool() == Some(true)
        || claims["email_verified"].as_str() == Some("true");
    if !["accounts.google.com", "https://accounts.google.com"].contains(&iss)
        || !aud_ok
        || !fresh
        || !verified
    {
        return None;
    }
    Some((
        claims["sub"].as_str().filter(|s| !s.is_empty())?.into(),
        claims["email"].as_str().filter(|s| !s.is_empty())?.into(),
    ))
}

/// Read one HTTP request line from the loopback callback; reply and return the path+query.
async fn read_request(stream: &mut tokio::net::TcpStream) -> Option<String> {
    let mut buffer = vec![0u8; 8192];
    let mut used = 0;
    loop {
        let n = tokio::time::timeout(Duration::from_secs(10), stream.read(&mut buffer[used..]))
            .await
            .ok()?
            .ok()?;
        if n == 0 {
            return None;
        }
        used += n;
        if buffer[..used].windows(4).any(|w| w == b"\r\n\r\n") || used == buffer.len() {
            break;
        }
    }
    let text = String::from_utf8_lossy(&buffer[..used]);
    let line = text.lines().next()?;
    let mut parts = line.split(' ');
    (parts.next()? == "GET").then(|| parts.next().map(String::from))?
}

async fn respond(stream: &mut tokio::net::TcpStream, status: &str, body: &str) {
    let reply = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(reply.as_bytes()).await;
    let _ = stream.shutdown().await;
}

/// `connectGoogle`: PKCE + loopback sign-in in the system browser.
pub async fn connect(
    oauth: OAuthClient,
    open: impl FnOnce(&str) -> Result<()>,
) -> Result<SignedIn> {
    if !oauth.client_id.ends_with(".apps.googleusercontent.com") {
        return Err(Failure::msg(
            "Google sign-in is not configured in this build. Ask the app developer to configure its Desktop OAuth client, or use Advanced developer setup.",
        ));
    }
    let verifier = random_b64(48);
    let state: String = (0..32)
        .map(|_| format!("{:02x}", rand::random::<u8>()))
        .collect();
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|_| Failure::msg("Could not start local sign-in callback."))?;
    let port = listener
        .local_addr()
        .map_err(|_| Failure::msg("Could not start local sign-in callback."))?
        .port();
    let redirect = format!("http://127.0.0.1:{port}/oauth/callback");
    let mut stage = "browser sign-in";
    let result: Result<SignedIn> = async {
        let mut url = url::Url::parse(AUTH_URL).expect("auth url");
        url.query_pairs_mut()
            .append_pair("access_type", "offline")
            .append_pair("prompt", "select_account consent")
            .append_pair("scope", &SCOPES.join(" "))
            .append_pair("state", &state)
            .append_pair("code_challenge", &challenge)
            .append_pair("code_challenge_method", "S256")
            .append_pair("response_type", "code")
            .append_pair("client_id", &oauth.client_id)
            .append_pair("redirect_uri", &redirect);
        open(url.as_str())?;
        let code = tokio::time::timeout(Duration::from_secs(180), async {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    continue;
                };
                let Some(target) = read_request(&mut stream).await else {
                    continue;
                };
                let Ok(parsed) = url::Url::parse(&format!("http://127.0.0.1{target}")) else {
                    continue;
                };
                if parsed.path() != "/oauth/callback" {
                    respond(&mut stream, "404 Not Found", "").await;
                    continue;
                }
                let param = |k: &str| {
                    parsed
                        .query_pairs()
                        .find(|(key, _)| key == k)
                        .map(|(_, v)| v.into_owned())
                };
                if !constant_time_eq(
                    param("state").unwrap_or_default().as_bytes(),
                    state.as_bytes(),
                ) {
                    respond(&mut stream, "400 Bad Request", "Invalid sign-in state.").await;
                    continue;
                }
                return match param("code") {
                    Some(code) => {
                        respond(
                            &mut stream,
                            "200 OK",
                            "Sign-in received. You can close this tab and return to MISO.",
                        )
                        .await;
                        Ok(code)
                    }
                    None => {
                        respond(&mut stream, "200 OK", "Sign-in cancelled. Return to MISO.").await;
                        let reason = if param("error").as_deref() == Some("access_denied") {
                            "access_denied"
                        } else {
                            "cancelled"
                        };
                        Err(Failure::SignIn {
                            reason,
                            stage: "browser sign-in",
                        })
                    }
                };
            }
        })
        .await
        .map_err(|_| Failure::SignIn {
            reason: "timeout",
            stage: "browser sign-in",
        })??;

        stage = "token exchange";
        let http = http_client();
        let response = http
            .post(&oauth.token_url)
            .form(&oauth.form(vec![
                ("grant_type", "authorization_code".into()),
                ("code", code),
                ("code_verifier", verifier.clone()),
                ("redirect_uri", redirect.clone()),
            ]))
            .send()
            .await
            .map_err(network)?;
        if !response.status().is_success() {
            return Err(google_failure(response).await);
        }
        let tokens: Value = response.json().await.map_err(network)?;
        let refresh = tokens["refresh_token"].as_str().ok_or(Failure::SignIn {
            reason: "missing_refresh_token",
            stage: "token exchange",
        })?;
        let id_token = tokens["id_token"].as_str().ok_or(Failure::SignIn {
            reason: "missing_identity",
            stage: "token exchange",
        })?;
        stage = "account verification";
        let (id, email) = id_token_claims(id_token, &oauth.client_id).ok_or(Failure::SignIn {
            reason: "missing_identity",
            stage: "account verification",
        })?;
        let mut auth = GoogleAuth::new(oauth.clone(), Some(refresh.into()), None);
        if let Some(access) = tokens["access_token"].as_str() {
            auth = auth.with_access(access.into(), tokens["expires_in"].as_u64().unwrap_or(3600));
        }
        Ok(SignedIn {
            auth: Arc::new(auth),
            id,
            email,
            refresh_token: refresh.into(),
        })
    }
    .await;
    result.map_err(|e| sign_in_error(e, stage))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uri_components_match_javascript() {
        assert_eq!(
            encode_component("name+space@example.test"),
            "name%2Bspace%40example.test"
        );
        assert_eq!(encode_component("a:b ü"), "a%3Ab%20%C3%BC");
        assert_eq!(encode_component("-_.!~*'()"), "-_.!~*'()");
        assert_eq!(decode_component("a%3Ab%20%C3%BC").unwrap(), "a:b ü");
        assert!(decode_component("%E0%A4%A").is_none());
        assert!(decode_component("%FF").is_none());
    }

    fn token(claims: Value) -> String {
        format!("x.{}.sig", URL_SAFE_NO_PAD.encode(claims.to_string()))
    }

    #[test]
    fn id_tokens_require_google_issuer_audience_expiry_and_verified_email() {
        let exp = crate::time::now_millis() / 1000 + 600;
        let good = json!({"iss": "https://accounts.google.com", "aud": "c.apps.googleusercontent.com",
            "exp": exp, "sub": "123", "email": "a@example.test", "email_verified": true});
        assert_eq!(
            id_token_claims(&token(good.clone()), "c.apps.googleusercontent.com"),
            Some(("123".into(), "a@example.test".into()))
        );
        for (k, v) in [
            ("iss", json!("evil")),
            ("aud", json!("other")),
            ("exp", json!(1)),
            ("email_verified", json!(false)),
        ] {
            let mut bad = good.clone();
            bad[k] = v;
            assert!(
                id_token_claims(&token(bad), "c.apps.googleusercontent.com").is_none(),
                "{k}"
            );
        }
    }

    #[tokio::test]
    async fn sign_in_requires_a_desktop_client_id() {
        let e = connect(OAuthClient::new("", None), |_| Ok(()))
            .await
            .err()
            .unwrap();
        assert!(e.user_message().contains("not configured"));
    }

    #[tokio::test]
    async fn loopback_rejects_bad_state_then_accepts_cancel() {
        let oauth = OAuthClient::new("c.apps.googleusercontent.com", None);
        let opened = Arc::new(Mutex::new(String::new()));
        let seen = opened.clone();
        let task = tokio::spawn(connect(oauth, move |url| {
            *seen.lock().unwrap() = url.to_string();
            Ok(())
        }));
        let url = loop {
            let u = opened.lock().unwrap().clone();
            if !u.is_empty() {
                break url::Url::parse(&u).unwrap();
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        let param = |k: &str| {
            url.query_pairs()
                .find(|(key, _)| key == k)
                .unwrap()
                .1
                .into_owned()
        };
        assert_eq!(param("code_challenge_method"), "S256");
        assert!(param("scope").contains("calendar.app.created"));
        let redirect = param("redirect_uri");
        let client = reqwest::Client::new();
        let bad = client
            .get(format!("{redirect}?state=wrong&code=x"))
            .send()
            .await
            .unwrap();
        assert_eq!(bad.status().as_u16(), 400);
        let other = client
            .get(redirect.replace("/oauth/callback", "/other"))
            .send()
            .await
            .unwrap();
        assert_eq!(other.status().as_u16(), 404);
        let state = param("state");
        let cancel = client
            .get(format!("{redirect}?state={state}&error=access_denied"))
            .send()
            .await
            .unwrap();
        assert_eq!(
            cancel.text().await.unwrap(),
            "Sign-in cancelled. Return to MISO."
        );
        let err = task.await.unwrap().err().unwrap();
        assert!(err.user_message().contains("GOOGLE_ACCESS_DENIED"));
        assert!(err.user_message().contains("Stage: browser sign-in"));
    }
}

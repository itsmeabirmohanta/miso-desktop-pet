//! Calendar providers, multi-account routing and event helpers
//! (src/main/calendar/* in the Electron build).

pub mod accounts;
pub mod google;
pub mod manual;
pub mod mapping;
#[cfg(any(test, debug_assertions))]
pub mod mock;

use async_trait::async_trait;
use futures::{StreamExt, stream};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::future::Future;
use std::time::Duration;

use crate::error::{Failure, Result, rate_limited};

/// A Google event object plus `calendarId`, `calendarZone` and
/// `defaultOffsets`, kept as JSON so the renderer sees every Google field.
pub type Event = Value;

pub const CATEGORIES: [&str; 3] = ["task", "date", "reminder"];

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarInfo {
    pub id: String,
    pub title: String,
    pub role: String,
    pub time_zone: String,
    pub default_offsets: Vec<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_email: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub primary: Option<bool>,
}

impl CalendarInfo {
    pub fn writable(&self) -> bool {
        self.role == "owner" || self.role == "writer"
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct EventList {
    pub items: Vec<Event>,
    pub next_sync_token: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ListOptions {
    pub sync_token: Option<String>,
    pub time_min: Option<String>,
    pub time_max: Option<String>,
    pub query: Option<String>,
    pub single_events: bool,
}

#[async_trait]
pub trait CalendarProvider: Send + Sync {
    async fn list_calendars(&self) -> Result<Vec<CalendarInfo>>;
    async fn ensure_calendar(&self, category: &str, time_zone: &str) -> Result<String>;
    async fn list_events(&self, calendar_id: &str, options: ListOptions) -> Result<EventList>;
    async fn get_event(&self, calendar_id: &str, id: &str) -> Result<Event>;
    async fn create_event(&self, calendar_id: &str, event: Value) -> Result<Event>;
    async fn update_event(
        &self,
        calendar_id: &str,
        id: &str,
        patch: Value,
        etag: Option<&str>,
    ) -> Result<Event>;
    async fn delete_event(&self, calendar_id: &str, id: &str, etag: Option<&str>) -> Result<()>;
}

/// Read a nested string field, e.g. `text(e, &["start", "dateTime"])`.
pub fn text<'a>(event: &'a Value, path: &[&str]) -> Option<&'a str> {
    let mut v = event;
    for key in path {
        v = v.get(key)?;
    }
    v.as_str()
}

pub fn has_recurrence(event: &Value) -> bool {
    event
        .get("recurrence")
        .and_then(Value::as_array)
        .is_some_and(|r| !r.is_empty())
}

/// `{...event, ...extra}` for a JSON object.
pub fn with_fields(event: &Value, extra: &[(&str, Value)]) -> Value {
    let mut map = event.as_object().cloned().unwrap_or_default();
    for (k, v) in extra {
        map.insert((*k).to_string(), v.clone());
    }
    Value::Object(map)
}

pub fn object(pairs: Vec<(&str, Value)>) -> Value {
    Value::Object(
        pairs
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect::<Map<_, _>>(),
    )
}

/// `retryRead`: back off 429/5xx and 403 rate limits, at most 3 retries.
pub async fn retry_read<T, F, Fut, S, SFut>(mut read: F, sleep: S) -> Result<T>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T>>,
    S: Fn(Duration) -> SFut,
    SFut: Future<Output = ()>,
{
    let mut attempt = 0u32;
    loop {
        match read().await {
            Ok(v) => return Ok(v),
            Err(error) => {
                let (status, limited) = match &error {
                    Failure::Google(g) => (
                        g.status.unwrap_or(0),
                        g.status == Some(403) && rate_limited(g),
                    ),
                    _ => (0, false),
                };
                if attempt >= 3 || (!limited && ![429, 500, 502, 503, 504].contains(&status)) {
                    return Err(error);
                }
                let jitter = rand::random::<f64>() * 250.0;
                let ms = (500.0 * 2f64.powi(attempt as i32)).min(8000.0) + jitter;
                sleep(Duration::from_millis(ms as u64)).await;
                attempt += 1;
            }
        }
    }
}

pub async fn sleep(duration: Duration) {
    tokio::time::sleep(duration).await;
}

/// `mapLimited`: run at most `limit` futures at once, results in input order.
pub async fn map_limited<T, R, F, Fut>(items: Vec<T>, limit: usize, f: F) -> Result<Vec<R>>
where
    F: Fn(T, usize) -> Fut,
    Fut: Future<Output = R>,
{
    if limit < 1 {
        return Err(Failure::msg("Concurrency must be a positive integer."));
    }
    Ok(
        stream::iter(items.into_iter().enumerate().map(|(i, item)| f(item, i)))
            .buffered(limit)
            .collect()
            .await,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::GoogleError;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn google(status: u16, reasons: &[&str]) -> Failure {
        Failure::Google(GoogleError {
            status: Some(status),
            reasons: reasons.iter().map(|r| r.to_string()).collect(),
            ..Default::default()
        })
    }

    // Ported from tests/concurrency.test.ts.
    #[tokio::test]
    async fn map_limited_caps_concurrency_and_keeps_order() {
        let active = Arc::new(AtomicUsize::new(0));
        let maximum = Arc::new(AtomicUsize::new(0));
        let result = map_limited(vec![3u64, 1, 2, 0], 2, |delay, index| {
            let (active, maximum) = (active.clone(), maximum.clone());
            async move {
                let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                maximum.fetch_max(now, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(delay * 5)).await;
                active.fetch_sub(1, Ordering::SeqCst);
                index
            }
        })
        .await
        .unwrap();
        assert_eq!(result, vec![0, 1, 2, 3]);
        assert_eq!(maximum.load(Ordering::SeqCst), 2);
        assert!(
            map_limited(Vec::<u8>::new(), 2, |v, _| async move { v })
                .await
                .unwrap()
                .is_empty()
        );
        let err = map_limited(vec![1], 0, |v, _| async move { v })
            .await
            .unwrap_err();
        assert!(err.user_message().contains("positive integer"));
    }

    // Ported from tests/sync.test.ts (retryRead cases).
    #[tokio::test]
    async fn retry_read_backs_off_only_retryable_errors() {
        let sleeps = Arc::new(AtomicUsize::new(0));
        let nap = |_| {
            sleeps.fetch_add(1, Ordering::SeqCst);
            async {}
        };
        let calls = AtomicUsize::new(0);
        let ok = retry_read(
            || {
                let n = calls.fetch_add(1, Ordering::SeqCst);
                async move {
                    if n == 0 {
                        Err(google(429, &[]))
                    } else {
                        Ok("ok")
                    }
                }
            },
            nap,
        )
        .await;
        assert_eq!(ok.unwrap(), "ok");
        assert_eq!(sleeps.load(Ordering::SeqCst), 1);

        let denied = AtomicUsize::new(0);
        let err = retry_read(
            || {
                denied.fetch_add(1, Ordering::SeqCst);
                async { Err::<(), _>(google(403, &[])) }
            },
            nap,
        )
        .await
        .unwrap_err();
        assert_eq!(err.status(), Some(403));
        assert_eq!(denied.load(Ordering::SeqCst), 1);

        let limited = AtomicUsize::new(0);
        let ok = retry_read(
            || {
                let n = limited.fetch_add(1, Ordering::SeqCst);
                async move {
                    if n == 0 {
                        Err(google(403, &["userRateLimitExceeded"]))
                    } else {
                        Ok(1)
                    }
                }
            },
            nap,
        )
        .await;
        assert_eq!(ok.unwrap(), 1);
        assert_eq!(sleeps.load(Ordering::SeqCst), 2);

        let always = AtomicUsize::new(0);
        assert!(
            retry_read(
                || {
                    always.fetch_add(1, Ordering::SeqCst);
                    async { Err::<(), _>(google(503, &[])) }
                },
                nap,
            )
            .await
            .is_err()
        );
        assert_eq!(always.load(Ordering::SeqCst), 4);
    }
}

//! Port of src/main/sync/sync.ts: an incremental change feed per calendar,
//! with an expanded 35-day window refreshed only when something changed.

use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::calendar::{CalendarInfo, CalendarProvider, ListOptions, text, with_fields};
use crate::error::Result;
use crate::time;

struct State {
    tokens: HashMap<String, String>,
    last_window: i64,
    last_signature: String,
    dirty: bool,
    events: Vec<Value>,
}

pub type Save = Box<dyn Fn(&[Value]) + Send + Sync>;

pub struct SyncService {
    provider: Arc<dyn CalendarProvider>,
    save: Save,
    stopped: AtomicBool,
    /// Holding the lock serializes runs, like the Electron `busy` chain.
    state: tokio::sync::Mutex<State>,
}

impl SyncService {
    pub fn new(provider: Arc<dyn CalendarProvider>, cached: Vec<Value>, save: Save) -> Self {
        Self {
            provider,
            save,
            stopped: AtomicBool::new(false),
            state: tokio::sync::Mutex::new(State {
                tokens: HashMap::new(),
                last_window: 0,
                last_signature: String::new(),
                dirty: false,
                events: cached,
            }),
        }
    }

    pub fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
    }

    pub async fn run(&self, calendars: &[CalendarInfo], force: bool) -> Result<Vec<Value>> {
        let mut state = self.state.lock().await;
        let zone = time::local_zone();
        let now = time::now_in(zone);
        let mut ids: Vec<&str> = calendars.iter().map(|c| c.id.as_str()).collect();
        ids.sort();
        let signature = ids.join("|");
        let mut refresh = state.dirty
            || force
            || signature != state.last_signature
            || time::now_millis() - state.last_window > 3_600_000;
        for c in calendars {
            let token = state.tokens.get(&c.id).cloned();
            let feed = ListOptions {
                sync_token: token.clone(),
                single_events: false,
                ..Default::default()
            };
            match self.provider.list_events(&c.id, feed).await {
                Ok(result) => {
                    if let Some(next) = result.next_sync_token {
                        state.tokens.insert(c.id.clone(), next);
                    }
                    if token.is_none() || !result.items.is_empty() {
                        refresh = true;
                        state.dirty = true;
                    }
                }
                Err(error) if error.status() == Some(410) => {
                    state.tokens.remove(&c.id);
                    let options = ListOptions {
                        single_events: false,
                        ..Default::default()
                    };
                    let result = self.provider.list_events(&c.id, options).await?;
                    if let Some(next) = result.next_sync_token {
                        state.tokens.insert(c.id.clone(), next);
                    }
                    refresh = true;
                    state.dirty = true;
                }
                Err(error) => return Err(error),
            }
        }
        if refresh {
            let mut all = Vec::new();
            for c in calendars {
                // Four weeks ahead so the longest supported Google lead can fire now.
                let options = ListOptions {
                    time_min: Some(time::to_iso(time::plus_days(now, -1, zone))),
                    time_max: Some(time::to_iso(time::plus_days(now, 35, zone))),
                    single_events: true,
                    ..Default::default()
                };
                let result = self.provider.list_events(&c.id, options).await?;
                all.extend(
                    result
                        .items
                        .iter()
                        .filter(|e| text(e, &["status"]) != Some("cancelled"))
                        .map(|e| {
                            with_fields(
                                e,
                                &[
                                    ("calendarZone", json!(c.time_zone)),
                                    ("defaultOffsets", json!(c.default_offsets)),
                                ],
                            )
                        }),
                );
            }
            if self.stopped.load(Ordering::SeqCst) {
                return Ok(state.events.clone());
            }
            (self.save)(&all);
            state.events = all;
            state.last_window = time::now_millis();
            state.last_signature = signature;
            state.dirty = false;
        }
        Ok(state.events.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::EventList;
    use crate::calendar::mock::{Call, MockProvider};
    use crate::error::{Failure, GoogleError};
    use std::sync::Mutex;

    type Saved = Arc<Mutex<Vec<Vec<Value>>>>;

    fn calendars() -> Vec<CalendarInfo> {
        vec![CalendarInfo {
            id: "one".into(),
            title: "Calendar".into(),
            role: "owner".into(),
            time_zone: "UTC".into(),
            ..Default::default()
        }]
    }

    fn list(items: Vec<Value>, token: Option<&str>) -> Result<EventList> {
        Ok(EventList {
            items,
            next_sync_token: token.map(String::from),
        })
    }

    fn service(queue: Vec<Result<EventList>>) -> (SyncService, Arc<MockProvider>, Saved) {
        let provider = Arc::new(MockProvider::default());
        provider.list_queue.lock().unwrap().extend(queue);
        let saved = Arc::new(Mutex::new(Vec::new()));
        let s = saved.clone();
        let svc = SyncService::new(
            provider.clone(),
            Vec::new(),
            Box::new(move |e| s.lock().unwrap().push(e.to_vec())),
        );
        (svc, provider, saved)
    }

    fn options(p: &MockProvider) -> Vec<ListOptions> {
        p.calls()
            .into_iter()
            .filter_map(|c| match c {
                Call::List(_, o) => Some(o),
                _ => None,
            })
            .collect()
    }

    // Ported from tests/sync.test.ts.
    #[tokio::test]
    async fn unchanged_polls_keep_the_cached_window() {
        let event =
            json!({ "id": "cached", "calendarId": "one", "start": { "date": "2026-10-10" } });
        let (svc, p, _) = service(vec![list(vec![], Some("token")), list(vec![event], None)]);
        *p.events.lock().unwrap() = vec![];
        svc.run(&calendars(), false).await.unwrap();
        // The default mock answer has no items and no token: an unchanged feed.
        let second = svc.run(&calendars(), false).await.unwrap();
        assert_eq!(second[0]["id"], "cached");
        let calls = options(&p);
        assert_eq!(calls.len(), 3);
        assert_eq!(
            calls[2],
            ListOptions {
                sync_token: Some("token".into()),
                single_events: false,
                ..Default::default()
            }
        );
        svc.run(&calendars(), true).await.unwrap();
        let calls = options(&p);
        assert_eq!(calls.len(), 5);
        assert!(calls[4].single_events);
        assert!(calls[4].time_min.is_some() && calls[4].time_max.is_some());
    }

    #[tokio::test]
    async fn separates_change_feed_from_window_and_recovers_410() {
        let gone = Failure::Google(GoogleError {
            status: Some(410),
            ..Default::default()
        });
        let (svc, p, saved) = service(vec![
            list(vec![], Some("first")),
            list(
                vec![json!({ "id": "a", "calendarId": "one", "start": { "date": "2026-10-10" } })],
                None,
            ),
            Err(gone),
            list(vec![], Some("second")),
            list(vec![], None),
        ]);
        svc.run(&calendars(), false).await.unwrap();
        svc.run(&calendars(), false).await.unwrap();
        let calls = options(&p);
        assert_eq!(
            calls[0],
            ListOptions {
                sync_token: None,
                single_events: false,
                ..Default::default()
            }
        );
        assert!(calls[1].single_events);
        assert_eq!(
            calls[2],
            ListOptions {
                sync_token: Some("first".into()),
                single_events: false,
                ..Default::default()
            }
        );
        assert_eq!(calls[3].sync_token, None);
        assert_eq!(saved.lock().unwrap().last().unwrap(), &Vec::<Value>::new());
    }

    #[tokio::test]
    async fn retries_window_after_failed_fetch() {
        let (svc, p, _) = service(vec![
            list(vec![], Some("one")),
            list(vec![], None),
            list(vec![json!({ "id": "changed" })], Some("two")),
            Err(Failure::Network),
            list(vec![], Some("three")),
            list(vec![], None),
        ]);
        svc.run(&calendars(), false).await.unwrap();
        assert!(svc.run(&calendars(), false).await.is_err());
        svc.run(&calendars(), false).await.unwrap();
        assert_eq!(options(&p).len(), 6);
    }

    #[tokio::test]
    async fn does_not_commit_after_stop() {
        let (svc, _, saved) = service(vec![]);
        svc.stop();
        svc.run(&calendars(), false).await.unwrap();
        assert!(saved.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn window_events_carry_zone_and_default_offsets_and_skip_cancelled() {
        let (svc, _, _) = service(vec![
            list(vec![], Some("t")),
            list(
                vec![
                    json!({ "id": "x", "calendarId": "one" }),
                    json!({ "id": "y", "status": "cancelled" }),
                ],
                None,
            ),
        ]);
        let events = svc.run(&calendars(), false).await.unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["calendarZone"], "UTC");
        assert_eq!(events[0]["defaultOffsets"], json!([]));
    }
}

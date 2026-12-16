//! In-memory calendar provider for tests and the debug smoke harness.
//! Never compiled into release builds.

use async_trait::async_trait;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::Mutex;

use super::{CalendarInfo, CalendarProvider, Event, EventList, ListOptions, with_fields};
use crate::error::{Failure, Result};

#[derive(Clone, Debug, PartialEq)]
pub enum Call {
    ListCalendars,
    Ensure(String, String),
    List(String, ListOptions),
    Get(String, String),
    Create(String, Value),
    Update(String, String, Value, Option<String>),
    Delete(String, String, Option<String>),
}

#[derive(Default)]
pub struct MockProvider {
    pub calls: Mutex<Vec<Call>>,
    pub calendars: Mutex<Vec<CalendarInfo>>,
    pub calendars_error: Mutex<Option<Failure>>,
    /// Queued `list_events` results; when empty, `events` is returned.
    pub list_queue: Mutex<VecDeque<Result<EventList>>>,
    pub events: Mutex<Vec<Event>>,
    /// Queued `get_event` results; when empty, `event` is returned.
    pub get_queue: Mutex<VecDeque<Event>>,
    pub event: Mutex<Value>,
    pub write_error: Mutex<Option<Failure>>,
}

impl MockProvider {
    /// The fixture used by tests/accounts-manual.test.ts.
    pub fn sample() -> Self {
        let m = MockProvider::default();
        *m.calendars.lock().unwrap() = vec![CalendarInfo {
            id: "tasks".into(),
            title: "Tasks".into(),
            role: "owner".into(),
            time_zone: "UTC".into(),
            ..Default::default()
        }];
        *m.events.lock().unwrap() = vec![json!({ "id": "event", "calendarId": "tasks" })];
        *m.event.lock().unwrap() = json!({ "id": "event", "calendarId": "tasks", "summary": "Test", "etag": "v1", "start": { "date": "2099-01-01" } });
        m
    }

    pub fn calls(&self) -> Vec<Call> {
        self.calls.lock().unwrap().clone()
    }

    pub fn count(&self, f: impl Fn(&Call) -> bool) -> usize {
        self.calls.lock().unwrap().iter().filter(|c| f(c)).count()
    }

    fn record(&self, call: Call) {
        self.calls.lock().unwrap().push(call);
    }

    fn write_result(&self) -> Result<()> {
        match self.write_error.lock().unwrap().clone() {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }
}

#[async_trait]
impl CalendarProvider for MockProvider {
    async fn list_calendars(&self) -> Result<Vec<CalendarInfo>> {
        self.record(Call::ListCalendars);
        if let Some(e) = self.calendars_error.lock().unwrap().clone() {
            return Err(e);
        }
        Ok(self.calendars.lock().unwrap().clone())
    }
    async fn ensure_calendar(&self, category: &str, zone: &str) -> Result<String> {
        self.record(Call::Ensure(category.into(), zone.into()));
        Ok("tasks".into())
    }
    async fn list_events(&self, calendar_id: &str, options: ListOptions) -> Result<EventList> {
        self.record(Call::List(calendar_id.into(), options));
        if let Some(next) = self.list_queue.lock().unwrap().pop_front() {
            return next;
        }
        Ok(EventList {
            items: self.events.lock().unwrap().clone(),
            next_sync_token: None,
        })
    }
    async fn get_event(&self, calendar_id: &str, id: &str) -> Result<Event> {
        self.record(Call::Get(calendar_id.into(), id.into()));
        if let Some(next) = self.get_queue.lock().unwrap().pop_front() {
            return Ok(next);
        }
        Ok(self.event.lock().unwrap().clone())
    }
    async fn create_event(&self, calendar_id: &str, event: Value) -> Result<Event> {
        self.record(Call::Create(calendar_id.into(), event.clone()));
        self.write_result()?;
        Ok(with_fields(&event, &[("calendarId", json!(calendar_id))]))
    }
    async fn update_event(
        &self,
        calendar_id: &str,
        id: &str,
        patch: Value,
        etag: Option<&str>,
    ) -> Result<Event> {
        self.record(Call::Update(
            calendar_id.into(),
            id.into(),
            patch,
            etag.map(String::from),
        ));
        self.write_result()?;
        Ok(json!({ "id": id, "calendarId": calendar_id }))
    }
    async fn delete_event(&self, calendar_id: &str, id: &str, etag: Option<&str>) -> Result<()> {
        self.record(Call::Delete(
            calendar_id.into(),
            id.into(),
            etag.map(String::from),
        ));
        self.write_result()
    }
}

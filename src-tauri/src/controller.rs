//! Port of src/main/controller.ts: the AI command lifecycle. Creation writes
//! directly (the new event is returned for review); every change to an
//! existing event is previewed and written only after explicit confirmation.

use futures::future::BoxFuture;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::calendar::manual::Refresh;
use crate::calendar::mapping::{create_payload, update_payload};
use crate::calendar::{
    CalendarInfo, CalendarProvider, ListOptions, has_recurrence, text, with_fields,
};
use crate::error::{Failure, Result};
use crate::nlu::input::Context;
use crate::nlu::schema::Intent;
use crate::settings::PetCalendars;
use crate::time;

enum Pending {
    Select { intent: Intent, events: Vec<Value> },
    Scope { intent: Intent, event: Value },
    Confirm { intent: Intent, event: Value },
}

pub type Parser =
    Arc<dyn Fn(String, Option<Context>) -> BoxFuture<'static, Result<Intent>> + Send + Sync>;
pub type ProviderOpt = Arc<dyn Fn() -> Option<Arc<dyn CalendarProvider>> + Send + Sync>;

pub struct Controller {
    provider: ProviderOpt,
    parse: Parser,
    pet_calendars: Arc<dyn Fn() -> PetCalendars + Send + Sync>,
    calendars: Arc<dyn Fn() -> Vec<CalendarInfo> + Send + Sync>,
    refresh: Refresh,
    pending: Mutex<Option<Pending>>,
    clarification: Mutex<Option<Context>>,
    busy: AtomicBool,
}

struct Busy<'a>(&'a AtomicBool);

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

fn reply(text: impl Into<String>) -> Value {
    json!({ "text": text.into() })
}

fn reply_state(text: impl Into<String>, state: &str) -> Value {
    json!({ "text": text.into(), "state": state })
}

fn choice(id: &str, label: &str) -> Value {
    json!({ "id": id, "label": label })
}

/// `label()`: "Dentist · Mon, 12 Oct · 4:00 PM" in local time.
pub fn label(event: &Value) -> String {
    let start = match text(event, &["start", "dateTime"])
        .and_then(|d| time::parse_instant(d, chrono_tz::UTC))
    {
        Some(dt) => time::in_zone(dt, time::local_zone())
            .format("%a, %-d %b · %-I:%M %p")
            .to_string(),
        None => text(event, &["start", "date"])
            .unwrap_or("date unavailable")
            .to_string(),
    };
    format!(
        "{} · {start}",
        text(event, &["summary"]).unwrap_or("Untitled event")
    )
}

fn local_zone_of(event: &Value) -> String {
    text(event, &["start", "timeZone"])
        .or(text(event, &["calendarZone"]))
        .map(String::from)
        .unwrap_or_else(time::local_zone_name)
}

impl Controller {
    pub fn new(
        provider: ProviderOpt,
        parse: Parser,
        pet_calendars: Arc<dyn Fn() -> PetCalendars + Send + Sync>,
        calendars: Arc<dyn Fn() -> Vec<CalendarInfo> + Send + Sync>,
        refresh: Refresh,
    ) -> Self {
        Self {
            provider,
            parse,
            pet_calendars,
            calendars,
            refresh,
            pending: Mutex::new(None),
            clarification: Mutex::new(None),
            busy: AtomicBool::new(false),
        }
    }

    pub fn clear(&self) {
        *self.pending.lock().unwrap() = None;
        *self.clarification.lock().unwrap() = None;
    }

    pub fn is_busy(&self) -> bool {
        self.busy.load(Ordering::SeqCst)
    }

    fn enter(&self) -> Result<Busy<'_>> {
        if self.busy.swap(true, Ordering::SeqCst) {
            return Err(Failure::msg("I am still finishing your last command."));
        }
        Ok(Busy(&self.busy))
    }

    fn ask(&self, original: String, question: String, state: Option<&str>) -> Value {
        *self.clarification.lock().unwrap() = Some(Context {
            original,
            question: question.clone(),
        });
        match state {
            Some(s) => reply_state(question, s),
            None => reply(question),
        }
    }

    pub async fn command(&self, sentence: &str) -> Result<Value> {
        let _busy = self.enter()?;
        *self.pending.lock().unwrap() = None;
        let context = self.clarification.lock().unwrap().take();
        let intent = (self.parse)(sentence.to_string(), context.clone()).await?;
        let original = match &context {
            Some(c) => format!("{}\nFollow-up: {sentence}", c.original),
            None => sentence.to_string(),
        };
        if intent.clarification_needed.is_some()
            || intent.confidence < 0.8
            || intent.action == "unknown"
        {
            let question = intent
                .clarification_needed
                .clone()
                .unwrap_or_else(|| "Could you give me a title and a specific date or time?".into());
            return Ok(self.ask(original, question, Some("idle")));
        }
        let leads = intent
            .reminders_minutes_before
            .iter()
            .chain(intent.changes.reminders_minutes_before.iter().flatten());
        if leads.into_iter().any(|n| *n > 40320) {
            return Ok(reply_state(
                "Google reminders can be at most four weeks early. Please create a separate reminder with its own date for that earlier heads-up. Nothing was changed.",
                "idle",
            ));
        }
        let provider = (self.provider)()
            .ok_or_else(|| Failure::msg("Connect Google Calendar in Settings first."))?;
        if intent.action == "create" {
            if intent.start.is_none() || intent.title.trim().is_empty() {
                return Ok(self.ask(
                    original,
                    "What should I call it, and when is it due?".into(),
                    None,
                ));
            }
            let pets = (self.pet_calendars)();
            let calendar = match intent.category.as_str() {
                "date" => pets.date,
                "reminder" => pets.reminder,
                _ => pets.task,
            }
            .ok_or_else(|| {
                Failure::msg("Reconnect Google to finish creating your pet calendars.")
            })?;
            let mut payload = create_payload(&intent, &original, &time::local_zone_name())?;
            payload["id"] = json!(uuid::Uuid::new_v4().simple().to_string());
            let event = provider.create_event(&calendar, payload).await?;
            self.refresh_after_write().await;
            return Ok(json!({
                "text": format!("Scheduled in Google Calendar: {}. You can edit the details below.", label(&event)),
                "state": "happy",
                "scheduledEvent": event,
            }));
        }
        if intent.action != "query" && intent.target_query.trim().is_empty() {
            return Ok(reply(
                "Which event should I find? Include part of its title.",
            ));
        }
        let zone = time::local_zone();
        let now = time::now_in(zone);
        let mut events: Vec<Value> = Vec::new();
        for c in (self.calendars)() {
            let options = ListOptions {
                query: Some(intent.target_query.clone()).filter(|q| !q.is_empty()),
                single_events: true,
                time_min: Some(time::to_iso(time::plus_days(now, -1, zone))),
                time_max: Some(time::to_iso(time::plus_months(now, 12, zone))),
                sync_token: None,
            };
            let result = provider.list_events(&c.id, options).await?;
            events.extend(
                result
                    .items
                    .iter()
                    .filter(|e| {
                        text(e, &["status"]) != Some("cancelled")
                            && text(e, &["id"]).is_some_and(|i| !i.is_empty())
                    })
                    .map(|e| with_fields(e, &[("calendarZone", json!(c.time_zone))])),
            );
        }
        let start_of = |e: &Value| {
            text(e, &["start", "dateTime"])
                .or(text(e, &["start", "date"]))
                .unwrap_or("")
                .to_string()
        };
        events.sort_by_key(start_of);
        if intent.action == "query" {
            return Ok(reply(if events.is_empty() {
                "No matching upcoming events.".to_string()
            } else {
                events
                    .iter()
                    .take(8)
                    .map(label)
                    .collect::<Vec<_>>()
                    .join("\n")
            }));
        }
        // Offer the next occurrence of each recurring series, rather than a year's instances.
        let mut seen = HashSet::new();
        events.retain(|e| {
            let series = text(e, &["recurringEventId"])
                .or(text(e, &["id"]))
                .unwrap_or("");
            seen.insert(json!([e.get("calendarId"), series]).to_string())
        });
        if events.is_empty() {
            return Ok(reply(
                "I could not find that event in your selected calendars within the next year. Try another title.",
            ));
        }
        if events.len() > 15 {
            return Ok(reply(
                "There are many matches. Please include more of the title to narrow the search.",
            ));
        }
        if events.len() > 1 {
            let mut choices: Vec<Value> = events
                .iter()
                .enumerate()
                .map(|(i, e)| choice(&format!("event:{i}"), &label(e)))
                .collect();
            choices.push(choice("cancel", "Cancel"));
            *self.pending.lock().unwrap() = Some(Pending::Select { intent, events });
            return Ok(json!({ "text": "Which event did you mean?", "choices": choices }));
        }
        let event = events.remove(0);
        self.select(intent, event)
    }

    pub async fn choose(&self, id: &str) -> Result<Value> {
        if self.is_busy() {
            return Err(Failure::msg("I am still finishing your last command."));
        }
        if id == "cancel" {
            self.clear();
            return Ok(reply_state("Cancelled. Nothing was changed.", "idle"));
        }
        let pending = self.pending.lock().unwrap().take();
        let Some(pending) = pending else {
            return Err(Failure::msg(
                "That choice expired. Please enter the command again.",
            ));
        };
        match pending {
            Pending::Select { intent, events } => {
                let event = id
                    .strip_prefix("event:")
                    .and_then(|n| n.parse::<usize>().ok())
                    .and_then(|n| events.get(n))
                    .cloned();
                match event {
                    Some(event) => self.select(intent, event),
                    None => {
                        *self.pending.lock().unwrap() = Some(Pending::Select { intent, events });
                        Err(Failure::msg("Choose an event from the list."))
                    }
                }
            }
            Pending::Scope { intent, event } => {
                if id != "instance" && id != "series" {
                    *self.pending.lock().unwrap() = Some(Pending::Scope { intent, event });
                    return Err(Failure::msg("Choose this occurrence or the entire series."));
                }
                if id == "instance" && intent.changes.recurrence.is_some() {
                    *self.pending.lock().unwrap() = Some(Pending::Scope { intent, event });
                    return Err(Failure::msg(
                        "Recurrence changes apply to the series. Choose the entire series.",
                    ));
                }
                let restore = |intent: Intent, event: Value| {
                    *self.pending.lock().unwrap() = Some(Pending::Scope { intent, event })
                };
                let Some(provider) = (self.provider)() else {
                    restore(intent, event);
                    return Err(Failure::msg("Reconnect Google first."));
                };
                let target = if id == "series" {
                    let calendar = text(&event, &["calendarId"])
                        .unwrap_or_default()
                        .to_string();
                    let master = text(&event, &["recurringEventId"])
                        .or(text(&event, &["id"]))
                        .unwrap_or_default()
                        .to_string();
                    match provider.get_event(&calendar, &master).await {
                        Ok(m) => with_fields(
                            &m,
                            &[(
                                "calendarZone",
                                event.get("calendarZone").cloned().unwrap_or(Value::Null),
                            )],
                        ),
                        Err(e) => {
                            restore(intent, event);
                            return Err(e);
                        }
                    }
                } else {
                    event
                };
                self.confirm(intent, target, id == "series")
            }
            Pending::Confirm { intent, event } => {
                if id != "confirm" {
                    *self.pending.lock().unwrap() = Some(Pending::Confirm { intent, event });
                    return Err(Failure::msg("Confirm or cancel this change."));
                }
                let _busy = self.enter()?;
                let provider =
                    (self.provider)().ok_or_else(|| Failure::msg("Reconnect Google first."))?;
                let calendar = text(&event, &["calendarId"])
                    .unwrap_or_default()
                    .to_string();
                let event_id = text(&event, &["id"]).unwrap_or_default().to_string();
                let fresh = provider.get_event(&calendar, &event_id).await?;
                if fresh.get("etag") != event.get("etag") {
                    return Err(Failure::msg(
                        "That event changed since the preview. Enter the command again to review the latest version.",
                    ));
                }
                let fresh_calendar = text(&fresh, &["calendarId"])
                    .unwrap_or(&calendar)
                    .to_string();
                let fresh_id = text(&fresh, &["id"]).unwrap_or(&event_id).to_string();
                if intent.action == "delete" {
                    provider
                        .delete_event(&fresh_calendar, &fresh_id, text(&fresh, &["etag"]))
                        .await?;
                } else {
                    let zone = text(&fresh, &["start", "timeZone"])
                        .or(text(&event, &["calendarZone"]))
                        .map(String::from)
                        .unwrap_or_else(time::local_zone_name);
                    let patch = update_payload(&intent, &fresh, &zone)?;
                    provider
                        .update_event(&fresh_calendar, &fresh_id, patch, text(&fresh, &["etag"]))
                        .await?;
                }
                self.refresh_after_write().await;
                Ok(reply_state(
                    format!(
                        "{}: {}",
                        if intent.action == "delete" {
                            "Deleted"
                        } else {
                            "Updated"
                        },
                        text(&fresh, &["summary"]).unwrap_or("Untitled event")
                    ),
                    "happy",
                ))
            }
        }
    }

    fn select(&self, intent: Intent, event: Value) -> Result<Value> {
        let calendar = text(&event, &["calendarId"]).unwrap_or_default();
        let writable = (self.calendars)()
            .iter()
            .any(|c| c.id == calendar && c.writable());
        if !writable {
            return Ok(reply(
                "You have read-only access to that calendar. I cannot change the event.",
            ));
        }
        if text(&event, &["recurringEventId"]).is_some() || has_recurrence(&event) {
            let text = format!(
                "{}\nChange this occurrence or the entire series?",
                label(&event)
            );
            *self.pending.lock().unwrap() = Some(Pending::Scope { intent, event });
            return Ok(json!({ "text": text, "choices": [
                choice("instance", "This occurrence"), choice("series", "Entire series"), choice("cancel", "Cancel")
            ] }));
        }
        self.confirm(intent, event, false)
    }

    fn confirm(&self, intent: Intent, event: Value, series: bool) -> Result<Value> {
        let delete = intent.action == "delete";
        let mut text = format!(
            "{} {}?\n{}",
            if delete { "Delete" } else { "Update" },
            if series {
                "the entire series"
            } else {
                "this event"
            },
            label(&event)
        );
        if intent.action == "update" {
            let patch = update_payload(&intent, &event, &local_zone_of(&event))?;
            let mut merged = event.clone();
            for (k, v) in patch.as_object().into_iter().flatten() {
                merged[k] = v.clone();
            }
            text += &format!("\n→ {}", label(&merged));
            if patch.get("reminders").is_some() {
                let leads: Vec<String> = intent
                    .changes
                    .reminders_minutes_before
                    .iter()
                    .flatten()
                    .map(i64::to_string)
                    .collect();
                text += &format!("\nReminders: {} minutes before", leads.join(", "));
            }
            if let Some(r) = patch.get("recurrence").and_then(Value::as_array) {
                let joined = r
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", ");
                text += &format!(
                    "\nRecurrence: {}",
                    if joined.is_empty() { "None" } else { &joined }
                );
            }
        }
        *self.pending.lock().unwrap() = Some(Pending::Confirm { intent, event });
        Ok(json!({ "text": text, "choices": [
            choice("confirm", if delete { "Delete event" } else { "Apply change" }), choice("cancel", "Cancel")
        ] }))
    }

    async fn refresh_after_write(&self) {
        // The write succeeded; sync status reports any refresh failure separately.
        let _ = (self.refresh)().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::mock::{Call, MockProvider};
    use crate::nlu::schema::sample;

    fn intent() -> Value {
        json!({ "action": "update", "title": "", "start": null, "all_day": false, "target_query": "dentist",
            "changes": { "start": "2026-10-12T16:00:00+05:30", "all_day": false }, "confidence": 0.99 })
    }

    fn event() -> Value {
        json!({ "id": "a", "calendarId": "work", "summary": "Dentist", "etag": "v1",
            "start": { "dateTime": "2026-10-09T16:00:00+05:30" }, "end": { "dateTime": "2026-10-09T17:00:00+05:30" } })
    }

    type Parsed = Arc<Mutex<Vec<(String, Option<Context>)>>>;

    struct Fixture {
        controller: Controller,
        provider: Arc<MockProvider>,
        parsed: Parsed,
    }

    fn fixture(events: Vec<Value>, patch: Value) -> Fixture {
        let provider = Arc::new(MockProvider::default());
        *provider.events.lock().unwrap() = events;
        *provider.event.lock().unwrap() = event();
        let mut merged = intent();
        for (k, v) in patch.as_object().unwrap() {
            merged[k] = v.clone();
        }
        let parsed_intent = sample(merged);
        let parsed = Arc::new(Mutex::new(Vec::new()));
        let (p, log) = (provider.clone(), parsed.clone());
        let controller = Controller::new(
            Arc::new(move || Some(p.clone() as Arc<dyn CalendarProvider>)),
            Arc::new(move |s, c| {
                log.lock().unwrap().push((s, c));
                let i = parsed_intent.clone();
                Box::pin(async move { Ok(i) })
            }),
            Arc::new(|| PetCalendars {
                task: Some("tasks".into()),
                ..Default::default()
            }),
            Arc::new(|| {
                vec![CalendarInfo {
                    id: "work".into(),
                    title: "Work".into(),
                    role: "owner".into(),
                    time_zone: "Asia/Kolkata".into(),
                    ..Default::default()
                }]
            }),
            Arc::new(|| Box::pin(async { Ok(()) })),
        );
        Fixture {
            controller,
            provider,
            parsed,
        }
    }

    fn writes(p: &MockProvider) -> usize {
        p.count(|c| matches!(c, Call::Update(..) | Call::Delete(..) | Call::Create(..)))
    }

    // Ported from tests/controller.test.ts.
    #[tokio::test]
    async fn previews_an_edit_preserving_duration_and_writes_only_after_confirm() {
        let f = fixture(vec![event()], json!({}));
        let preview = f
            .controller
            .command("Move dentist to Monday 4pm")
            .await
            .unwrap();
        assert_eq!(preview["choices"][0]["id"], "confirm");
        assert_eq!(writes(&f.provider), 0);
        f.controller.choose("confirm").await.unwrap();
        let Some(Call::Update(_, _, patch, etag)) = f
            .provider
            .calls()
            .into_iter()
            .find(|c| matches!(c, Call::Update(..)))
        else {
            panic!("no update");
        };
        assert!(
            patch["end"]["dateTime"]
                .as_str()
                .unwrap()
                .contains("17:00:00")
        );
        assert_eq!(etag.as_deref(), Some("v1"));
    }

    #[tokio::test]
    async fn asks_which_event_when_several_match() {
        let mut other = event();
        other["id"] = json!("b");
        other["summary"] = json!("Dentist follow-up");
        let f = fixture(vec![event(), other], json!({}));
        let reply = f.controller.command("Move dentist").await.unwrap();
        assert_eq!(reply["choices"].as_array().unwrap().len(), 3);
        assert_eq!(writes(&f.provider), 0);
        assert!(
            f.controller.choose("event:1").await.unwrap()["text"]
                .as_str()
                .unwrap()
                .contains("follow-up")
        );
    }

    #[tokio::test]
    async fn asks_instance_or_series_and_confirms_series_deletion() {
        let mut recurring = event();
        recurring["recurringEventId"] = json!("series");
        let f = fixture(
            vec![recurring],
            json!({ "action": "delete", "changes": {} }),
        );
        let mut master = event();
        master["id"] = json!("series");
        master["recurrence"] = json!(["RRULE:FREQ=WEEKLY"]);
        *f.provider.event.lock().unwrap() = master;
        let reply = f.controller.command("Delete dentist").await.unwrap();
        assert!(
            reply["choices"]
                .as_array()
                .unwrap()
                .iter()
                .any(|c| c["id"] == "series")
        );
        let preview = f.controller.choose("series").await.unwrap();
        assert!(preview["text"].as_str().unwrap().contains("entire series"));
        assert_eq!(writes(&f.provider), 0);
        f.controller.choose("confirm").await.unwrap();
        assert_eq!(
            f.provider.calls().last(),
            Some(&Call::Delete(
                "work".into(),
                "series".into(),
                Some("v1".into())
            ))
        );
    }

    #[tokio::test]
    async fn cancel_clears_pending_deletion() {
        let f = fixture(vec![event()], json!({ "action": "delete", "changes": {} }));
        f.controller.command("Delete dentist").await.unwrap();
        f.controller.choose("cancel").await.unwrap();
        assert!(
            f.controller
                .choose("confirm")
                .await
                .unwrap_err()
                .user_message()
                .contains("expired")
        );
        assert_eq!(writes(&f.provider), 0);
    }

    #[tokio::test]
    async fn rejects_an_event_changed_since_the_preview() {
        let f = fixture(vec![event()], json!({}));
        f.controller.command("Move dentist").await.unwrap();
        let mut changed = event();
        changed["etag"] = json!("v2");
        *f.provider.event.lock().unwrap() = changed;
        assert!(
            f.controller
                .choose("confirm")
                .await
                .unwrap_err()
                .user_message()
                .contains("changed")
        );
        assert_eq!(writes(&f.provider), 0);
    }

    #[tokio::test]
    async fn low_confidence_asks_and_passes_context() {
        let f = fixture(
            vec![],
            json!({ "confidence": 0.3, "clarification_needed": "When?" }),
        );
        assert_eq!(
            f.controller.command("Remember report").await.unwrap()["text"],
            "When?"
        );
        f.controller.command("Friday").await.unwrap();
        assert_eq!(
            f.parsed.lock().unwrap()[1].1.as_ref().unwrap().original,
            "Remember report"
        );
        assert_eq!(writes(&f.provider), 0);
    }

    #[tokio::test]
    async fn creates_tagged_events_with_explicit_reminders() {
        let f = fixture(
            vec![],
            json!({ "action": "create", "title": "Report", "start": "2026-10-09T17:00:00+05:30", "changes": {} }),
        );
        let reply = f.controller.command("Report Friday 5pm").await.unwrap();
        assert_eq!(reply["scheduledEvent"]["summary"], "Report");
        let Some(Call::Create(calendar, payload)) = f
            .provider
            .calls()
            .into_iter()
            .find(|c| matches!(c, Call::Create(..)))
        else {
            panic!("no create");
        };
        assert_eq!(calendar, "tasks");
        assert_eq!(payload["extendedProperties"]["private"]["petApp"], "1");
        assert_eq!(payload["reminders"]["useDefault"], false);
        let id = payload["id"].as_str().unwrap();
        assert!(
            id.len() == 32
                && id
                    .chars()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        );
    }

    #[tokio::test]
    async fn keeps_a_requested_duration() {
        let f = fixture(
            vec![],
            json!({ "action": "create", "title": "Planning", "start": "2030-01-01T09:00:00Z", "duration_minutes": 60, "changes": {} }),
        );
        f.controller
            .command("Planning tomorrow at 9 for an hour")
            .await
            .unwrap();
        let Some(Call::Create(_, p)) = f
            .provider
            .calls()
            .into_iter()
            .find(|c| matches!(c, Call::Create(..)))
        else {
            panic!()
        };
        let ms = |path: &str| {
            time::parse_instant(p[path]["dateTime"].as_str().unwrap(), chrono_tz::UTC)
                .unwrap()
                .timestamp_millis()
        };
        assert_eq!(ms("end") - ms("start"), 3_600_000);
    }

    #[tokio::test]
    async fn overlong_leads_never_write() {
        let f = fixture(
            vec![],
            json!({ "action": "create", "title": "Birthday", "start": "2027-03-14", "all_day": true,
                "reminders_minutes_before": [50000], "changes": {} }),
        );
        let r = f
            .controller
            .command("Birthday five weeks before")
            .await
            .unwrap();
        assert!(r["text"].as_str().unwrap().contains("four weeks"));
        assert_eq!(writes(&f.provider), 0);
    }

    #[tokio::test]
    async fn read_only_calendars_are_refused_and_busy_is_released_on_error() {
        let mut foreign = event();
        foreign["calendarId"] = json!("other");
        let f = fixture(vec![foreign], json!({}));
        // The mock returns the same events for every calendar listing.
        let r = f.controller.command("Move dentist").await.unwrap();
        assert!(r["text"].as_str().unwrap().contains("read-only"));
        assert!(!f.controller.is_busy());
    }
}

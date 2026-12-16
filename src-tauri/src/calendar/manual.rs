//! Port of src/main/calendar/manual.ts: calendar features that never use AI.
//! Edits and deletions are previewed into a ticket and written only on
//! confirmation, against a fresh ETag.

use futures::future::BoxFuture;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use super::mapping::{create_payload, explicit_reminders};
use super::{CalendarInfo, CalendarProvider, has_recurrence, text};
use crate::error::{Failure, Result};
use crate::nlu::schema::{Changes, Intent};
use crate::settings::GoogleAccount;
use crate::time::{self, Iso};

const TICKET_LIFETIME_MS: i64 = 5 * 60000;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ManualInput {
    pub account_id: String,
    pub category: String,
    pub title: String,
    pub start: String,
    pub all_day: bool,
    pub yearly: bool,
    pub reminders: Vec<Value>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EditInput {
    pub title: String,
    pub start: String,
    pub end: String,
    pub reminders: Option<Vec<Value>>,
}

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// `z.array(z.number().int().min(0).max(40320)).max(5)`.
fn reminder_list(values: &[Value]) -> Option<Vec<i64>> {
    if values.len() > 5 {
        return None;
    }
    values
        .iter()
        .map(|v| {
            v.as_f64()
                .filter(|n| n.fract() == 0.0 && (0.0..=40320.0).contains(n))
                .map(|n| n as i64)
        })
        .collect()
}

fn invalid() -> Failure {
    Failure::msg("Check the event details and try again.")
}

/// `manualSchema.parse`.
pub fn parse_manual(value: Value) -> Result<(ManualInput, Vec<i64>)> {
    let mut input: ManualInput = serde_json::from_value(value).map_err(|_| invalid())?;
    input.title = input.title.trim().to_string();
    let ok = !input.account_id.is_empty()
        && utf16_len(&input.account_id) <= 300
        && ["task", "date", "reminder"].contains(&input.category.as_str())
        && !input.title.is_empty()
        && utf16_len(&input.title) <= 300
        && utf16_len(&input.start) <= 100;
    let reminders = reminder_list(&input.reminders)
        .filter(|_| ok)
        .ok_or_else(invalid)?;
    Ok((input, reminders))
}

pub fn parse_edit(value: Value) -> Result<(EditInput, Option<Vec<i64>>)> {
    let mut input: EditInput = serde_json::from_value(value).map_err(|_| invalid())?;
    input.title = input.title.trim().to_string();
    let ok = !input.title.is_empty()
        && utf16_len(&input.title) <= 300
        && utf16_len(&input.start) <= 100
        && utf16_len(&input.end) <= 100;
    let reminders = match &input.reminders {
        None => None,
        Some(r) => Some(reminder_list(r).ok_or_else(invalid)?),
    };
    if !ok {
        return Err(invalid());
    }
    Ok((input, reminders))
}

struct PendingEdit {
    event: Value,
    patch: Value,
    expires: i64,
}

struct PendingDelete {
    event: Value,
    series: bool,
    expires: i64,
}

pub type Refresh = Arc<dyn Fn() -> BoxFuture<'static, Result<()>> + Send + Sync>;
pub type ProviderFn = Arc<dyn Fn() -> Result<Arc<dyn CalendarProvider>> + Send + Sync>;

pub struct ManualService {
    provider: ProviderFn,
    accounts: Arc<dyn Fn() -> Vec<GoogleAccount> + Send + Sync>,
    calendars: Arc<dyn Fn() -> Vec<CalendarInfo> + Send + Sync>,
    refresh: Refresh,
    edits: Mutex<HashMap<String, PendingEdit>>,
    deletions: Mutex<HashMap<String, PendingDelete>>,
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
}

fn prune<T>(map: &mut HashMap<String, T>, expires: impl Fn(&T) -> i64, now: i64) {
    map.retain(|_, p| expires(p) >= now);
    if map.len() >= 20 {
        map.clear();
    }
}

fn format_moment(value: &Iso, all_day: bool) -> String {
    match value {
        Iso::Date(d) => d.format("%d %b %Y").to_string(),
        Iso::Instant(i) => i
            .format(if all_day {
                "%d %b %Y"
            } else {
                "%d %b %Y, %H:%M"
            })
            .to_string(),
    }
}

impl ManualService {
    pub fn new(
        provider: ProviderFn,
        accounts: Arc<dyn Fn() -> Vec<GoogleAccount> + Send + Sync>,
        calendars: Arc<dyn Fn() -> Vec<CalendarInfo> + Send + Sync>,
        refresh: Refresh,
    ) -> Self {
        Self {
            provider,
            accounts,
            calendars,
            refresh,
            edits: Mutex::default(),
            deletions: Mutex::default(),
            now: Arc::new(time::now_millis),
        }
    }

    fn calendar(&self, id: &str) -> Option<CalendarInfo> {
        (self.calendars)().into_iter().find(|c| c.id == id)
    }

    pub async fn create(&self, value: Value) -> Result<String> {
        let (input, reminders) = parse_manual(value)?;
        let accounts = (self.accounts)();
        let account = accounts
            .iter()
            .find(|a| a.id == input.account_id)
            .ok_or_else(|| Failure::msg("Choose a connected account."))?;
        let calendar = match input.category.as_str() {
            "date" => &account.pet_calendars.date,
            "reminder" => &account.pet_calendars.reminder,
            _ => &account.pet_calendars.task,
        };
        let calendar = calendar.clone().ok_or_else(|| {
            Failure::msg("Sign in again to finish setting up this account’s task calendars.")
        })?;
        let zone_name = time::local_zone_name();
        let zone = time::zone(&zone_name);
        let parsed = time::parse_iso(&input.start, zone);
        let (Some(parsed), true) = (parsed, input.all_day == time::is_date(&input.start)) else {
            return Err(Failure::msg("Choose a valid date and time."));
        };
        let millis = match parsed {
            Iso::Date(d) => time::start_of_day(d, zone)
                .map(|d| d.timestamp_millis())
                .unwrap_or(i64::MIN),
            Iso::Instant(i) => i.timestamp_millis(),
        };
        let today = time::start_of_day(time::now_in(zone).date_naive(), zone)
            .map(|d| d.timestamp_millis())
            .unwrap_or(0);
        if millis < today {
            return Err(Failure::msg("Choose today or a future date."));
        }
        if input.yearly && !input.all_day {
            return Err(Failure::msg("Yearly important dates must be all-day."));
        }
        let start = match parsed {
            Iso::Date(d) => time::to_iso_date(d),
            Iso::Instant(i) => time::to_iso(time::in_zone(i, zone)),
        };
        let intent = Intent {
            action: "create".into(),
            category: input.category.clone(),
            title: input.title.clone(),
            start: Some(start),
            duration_minutes: None,
            all_day: input.all_day,
            recurrence: input.yearly.then(|| "RRULE:FREQ=YEARLY".into()),
            reminders_minutes_before: reminders,
            target_query: String::new(),
            changes: Changes::default(),
            confidence: 1.0,
            clarification_needed: None,
        };
        let mut event = create_payload(&intent, "Created manually in MISO", &zone_name)?;
        event["id"] = json!(uuid::Uuid::new_v4().simple().to_string());
        (self.provider)()?.create_event(&calendar, event).await?;
        Ok(self
            .finish(format!("Added “{}” to {}.", input.title, account.email))
            .await)
    }

    pub async fn preview(&self, calendar_id: &str, event_id: &str, scope: &str) -> Result<Value> {
        let calendar = self
            .calendar(calendar_id)
            .filter(CalendarInfo::writable)
            .ok_or_else(|| Failure::msg("You cannot delete events from this calendar."))?;
        let provider = (self.provider)()?;
        let mut event = provider.get_event(calendar_id, event_id).await?;
        let master = text(&event, &["recurringEventId"]).map(String::from);
        let recurring = master.is_some() || has_recurrence(&event);
        if scope == "series" {
            if let Some(master) = master {
                event = provider.get_event(calendar_id, &master).await?;
            }
        }
        if text(&event, &["status"]) == Some("cancelled") {
            return Err(Failure::msg(
                "This event was already deleted. Refresh the calendar.",
            ));
        }
        let title = format!(
            "{} · {}{}",
            text(&event, &["summary"]).unwrap_or("Untitled event"),
            text(&event, &["start", "dateTime"])
                .or(text(&event, &["start", "date"]))
                .unwrap_or(""),
            if recurring && scope == "series" {
                " · Entire series"
            } else {
                ""
            }
        );
        let ticket = uuid::Uuid::new_v4().to_string();
        let now = (self.now)();
        let mut deletions = self.deletions.lock().unwrap();
        prune(&mut deletions, |p| p.expires, now);
        deletions.insert(
            ticket.clone(),
            PendingDelete {
                event,
                series: scope == "series",
                expires: now + TICKET_LIFETIME_MS,
            },
        );
        Ok(json!({
            "ticket": ticket,
            "title": title,
            "calendar": format!("{} · {}", calendar.title, calendar.account_email.unwrap_or_default()),
            "recurring": recurring,
        }))
    }

    pub async fn preview_edit(
        &self,
        calendar_id: &str,
        event_id: &str,
        value: Value,
    ) -> Result<Value> {
        let (input, reminders) = parse_edit(value)?;
        let calendar = self
            .calendar(calendar_id)
            .filter(CalendarInfo::writable)
            .ok_or_else(|| Failure::msg("This calendar is read-only."))?;
        let event = (self.provider)()?.get_event(calendar_id, event_id).await?;
        if text(&event, &["status"]) == Some("cancelled") {
            return Err(Failure::msg(
                "This event was deleted. Refresh the calendar.",
            ));
        }
        if has_recurrence(&event) && text(&event, &["recurringEventId"]).is_none() {
            return Err(Failure::msg(
                "Edit an entire repeating series in Google Calendar.",
            ));
        }
        let all_day = text(&event, &["start", "date"]).is_some();
        let zone = time::local_zone();
        let invalid = || Failure::msg("Enter valid dates. The end must be after the start.");
        let (Some(start), Some(end)) = (
            time::parse_iso(&input.start, zone),
            time::parse_iso(&input.end, zone),
        ) else {
            return Err(invalid());
        };
        let millis = |v: &Iso| match v {
            Iso::Date(d) => time::start_of_day(*d, zone)
                .map(|d| d.timestamp_millis())
                .unwrap_or(0),
            Iso::Instant(i) => i.timestamp_millis(),
        };
        if millis(&end) <= millis(&start)
            || [&input.start, &input.end]
                .iter()
                .any(|v| time::is_date(v) != all_day)
        {
            return Err(invalid());
        }
        if text(&event, &["etag"]).is_none() {
            return Err(Failure::msg(
                "Google did not return an event version. Refresh and try again.",
            ));
        }
        let moment = |v: &Iso| match v {
            Iso::Date(d) => json!({ "date": time::to_iso_date(*d) }),
            Iso::Instant(i) => json!({ "dateTime": time::to_iso(*i) }),
        };
        let mut patch =
            json!({ "summary": input.title, "start": moment(&start), "end": moment(&end) });
        if let Some(r) = &reminders {
            patch["reminders"] = explicit_reminders(r)?;
        }
        let mut summary = format!(
            "{}\n{} → {}\n{} · {}",
            input.title,
            format_moment(&start, all_day),
            format_moment(&end, all_day),
            calendar.title,
            calendar.account_email.unwrap_or_default()
        );
        if let Some(r) = &reminders {
            summary += &if r.is_empty() {
                "\nReminders: None".to_string()
            } else {
                format!(
                    "\nReminders: {} minutes before",
                    r.iter().map(i64::to_string).collect::<Vec<_>>().join(", ")
                )
            };
        }
        if text(&event, &["recurringEventId"]).is_some() {
            summary += "\nOnly this occurrence will change.";
        }
        let now = (self.now)();
        let ticket = uuid::Uuid::new_v4().to_string();
        let mut edits = self.edits.lock().unwrap();
        prune(&mut edits, |p| p.expires, now);
        edits.insert(
            ticket.clone(),
            PendingEdit {
                event,
                patch,
                expires: now + TICKET_LIFETIME_MS,
            },
        );
        Ok(json!({ "ticket": ticket, "summary": summary }))
    }

    pub fn cancel_edit(&self, ticket: &str) {
        self.edits.lock().unwrap().remove(ticket);
    }

    pub fn cancel(&self, ticket: &str) {
        self.deletions.lock().unwrap().remove(ticket);
    }

    pub fn clear(&self) {
        self.edits.lock().unwrap().clear();
        self.deletions.lock().unwrap().clear();
    }

    pub async fn confirm_edit(&self, ticket: &str) -> Result<String> {
        let pending = self.edits.lock().unwrap().remove(ticket);
        let pending = pending
            .filter(|p| p.expires >= (self.now)())
            .ok_or_else(|| Failure::msg("This confirmation expired. Review the event again."))?;
        let calendar_id = text(&pending.event, &["calendarId"])
            .unwrap_or_default()
            .to_string();
        if !self.calendar(&calendar_id).is_some_and(|c| c.writable()) {
            return Err(Failure::msg(
                "Calendar access changed. Nothing was updated.",
            ));
        }
        let provider = (self.provider)()?;
        let id = text(&pending.event, &["id"])
            .unwrap_or_default()
            .to_string();
        let fresh = provider.get_event(&calendar_id, &id).await?;
        if fresh.get("etag") != pending.event.get("etag") {
            return Err(Failure::msg(
                "The event changed after your preview. Review it again.",
            ));
        }
        let fresh_calendar = text(&fresh, &["calendarId"])
            .unwrap_or(&calendar_id)
            .to_string();
        let fresh_id = text(&fresh, &["id"]).unwrap_or(&id).to_string();
        let summary = pending.patch["summary"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        provider
            .update_event(
                &fresh_calendar,
                &fresh_id,
                pending.patch,
                text(&fresh, &["etag"]),
            )
            .await?;
        Ok(self.finish(format!("Updated “{summary}”.")).await)
    }

    pub async fn confirm(&self, ticket: &str) -> Result<String> {
        let pending = self.deletions.lock().unwrap().remove(ticket);
        let pending = pending
            .filter(|p| p.expires >= (self.now)())
            .ok_or_else(|| Failure::msg("This confirmation expired. Review the event again."))?;
        let calendar_id = text(&pending.event, &["calendarId"])
            .unwrap_or_default()
            .to_string();
        if self.calendar(&calendar_id).is_none() {
            return Err(Failure::msg(
                "This account or calendar was removed. Nothing was deleted.",
            ));
        }
        let provider = (self.provider)()?;
        let id = text(&pending.event, &["id"])
            .unwrap_or_default()
            .to_string();
        let fresh = provider.get_event(&calendar_id, &id).await?;
        if fresh.get("etag") != pending.event.get("etag") {
            return Err(Failure::msg(
                "The event changed after your preview. Review it again before deleting.",
            ));
        }
        let fresh_calendar = text(&fresh, &["calendarId"])
            .unwrap_or(&calendar_id)
            .to_string();
        let fresh_id = text(&fresh, &["id"]).unwrap_or(&id).to_string();
        provider
            .delete_event(&fresh_calendar, &fresh_id, text(&fresh, &["etag"]))
            .await?;
        Ok(self
            .finish(format!(
                "Deleted {} “{}”.",
                if pending.series {
                    "the series"
                } else {
                    "the event"
                },
                text(&fresh, &["summary"]).unwrap_or("Untitled event")
            ))
            .await)
    }

    async fn finish(&self, message: String) -> String {
        match (self.refresh)().await {
            Ok(()) => message,
            Err(_) => {
                message
                    + " Google saved the change, but the local view could not refresh. Retry sync; do not repeat the change."
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::mock::{Call, MockProvider};
    use crate::settings::PetCalendars;
    use std::sync::atomic::{AtomicBool, Ordering};

    struct Fixture {
        service: ManualService,
        provider: Arc<MockProvider>,
        calendars: Arc<Mutex<Vec<CalendarInfo>>>,
        refresh_fails: Arc<AtomicBool>,
    }

    fn manual() -> Fixture {
        let provider = Arc::new(MockProvider::sample());
        let calendars = Arc::new(Mutex::new(provider.calendars.lock().unwrap().clone()));
        let refresh_fails = Arc::new(AtomicBool::new(false));
        let (p, c, f) = (provider.clone(), calendars.clone(), refresh_fails.clone());
        let service = ManualService::new(
            Arc::new(move || Ok(p.clone() as Arc<dyn CalendarProvider>)),
            Arc::new(|| {
                vec![GoogleAccount {
                    id: "a".into(),
                    email: "a@example.test".into(),
                    pet_calendars: PetCalendars {
                        task: Some("tasks".into()),
                        date: Some("dates".into()),
                        reminder: None,
                    },
                }]
            }),
            Arc::new(move || c.lock().unwrap().clone()),
            Arc::new(move || {
                let fail = f.load(Ordering::SeqCst);
                Box::pin(async move { if fail { Err(Failure::Network) } else { Ok(()) } })
            }),
        );
        Fixture {
            service,
            provider,
            calendars,
            refresh_fails,
        }
    }

    fn edit() -> Value {
        json!({ "title": "Updated title", "start": "2099-01-02", "end": "2099-01-03" })
    }

    fn updates(p: &MockProvider) -> usize {
        p.count(|c| matches!(c, Call::Update(..)))
    }

    fn deletes(p: &MockProvider) -> usize {
        p.count(|c| matches!(c, Call::Delete(..)))
    }

    // Ported from tests/accounts-manual.test.ts ("calendar features without AI").
    #[tokio::test]
    async fn previews_edits_then_patches_with_fresh_etag() {
        let f = manual();
        let p = f
            .service
            .preview_edit("tasks", "event", edit())
            .await
            .unwrap();
        assert_eq!(updates(&f.provider), 0);
        assert!(p["summary"].as_str().unwrap().contains("Updated title"));
        let ticket = p["ticket"].as_str().unwrap();
        f.service.confirm_edit(ticket).await.unwrap();
        assert_eq!(
            f.provider.calls().last(),
            Some(&Call::Update(
                "tasks".into(),
                "event".into(),
                json!({ "summary": "Updated title", "start": { "date": "2099-01-02" }, "end": { "date": "2099-01-03" } }),
                Some("v1".into())
            ))
        );
        assert!(
            f.service
                .confirm_edit(ticket)
                .await
                .unwrap_err()
                .user_message()
                .contains("expired")
        );
    }

    #[tokio::test]
    async fn cancels_edits_and_rejects_stale_previews() {
        let f = manual();
        let p = f
            .service
            .preview_edit("tasks", "event", edit())
            .await
            .unwrap();
        f.service.cancel_edit(p["ticket"].as_str().unwrap());
        assert!(
            f.service
                .confirm_edit(p["ticket"].as_str().unwrap())
                .await
                .unwrap_err()
                .user_message()
                .contains("expired")
        );
        let next = f
            .service
            .preview_edit("tasks", "event", edit())
            .await
            .unwrap();
        *f.provider.event.lock().unwrap() = json!({ "id": "event", "calendarId": "tasks", "summary": "Changed remotely",
            "etag": "v2", "start": { "date": "2099-01-01" } });
        assert!(
            f.service
                .confirm_edit(next["ticket"].as_str().unwrap())
                .await
                .unwrap_err()
                .user_message()
                .contains("changed")
        );
        assert_eq!(updates(&f.provider), 0);
    }

    #[tokio::test]
    async fn rejects_read_only_edits_and_invalid_end_dates() {
        let f = manual();
        let backwards = json!({ "title": "Test", "start": "2099-01-03", "end": "2099-01-02" });
        assert!(
            f.service
                .preview_edit("tasks", "event", backwards)
                .await
                .unwrap_err()
                .user_message()
                .contains("end must be after")
        );
        f.calendars.lock().unwrap()[0].role = "reader".into();
        assert!(
            f.service
                .preview_edit("tasks", "event", edit())
                .await
                .unwrap_err()
                .user_message()
                .contains("read-only")
        );
        assert!(
            f.service
                .preview_edit(
                    "tasks",
                    "event",
                    json!({ "title": "x", "start": "", "end": "", "extra": 1 })
                )
                .await
                .is_err()
        );
        assert_eq!(updates(&f.provider), 0);
    }

    #[tokio::test]
    async fn creates_yearly_dates_with_explicit_reminders() {
        let f = manual();
        let message = f
            .service
            .create(json!({ "accountId": "a", "category": "date", "title": "Birthday", "start": "2099-03-14",
                "allDay": true, "yearly": true, "reminders": [2340] }))
            .await
            .unwrap();
        assert!(message.contains("Added"));
        let Some(Call::Create(id, event)) = f
            .provider
            .calls()
            .into_iter()
            .find(|c| matches!(c, Call::Create(..)))
        else {
            panic!("no create");
        };
        assert_eq!(id, "dates");
        assert_eq!(event["recurrence"], json!(["RRULE:FREQ=YEARLY"]));
        assert_eq!(
            event["reminders"],
            json!({ "useDefault": false, "overrides": [{ "method": "popup", "minutes": 2340 }] })
        );
        assert_eq!(event["extendedProperties"]["private"]["petApp"], "1");
        assert_eq!(event["id"].as_str().unwrap().len(), 32);
    }

    #[tokio::test]
    async fn never_writes_invalid_accounts_past_dates_or_timed_yearly_events() {
        let f = manual();
        let input = json!({ "accountId": "a", "category": "task", "title": "Test", "start": "2099-01-01",
            "allDay": true, "yearly": false, "reminders": [0] });
        let variant = |k: &str, v: Value| {
            let mut i = input.clone();
            i[k] = v;
            i
        };
        let mut timed_yearly = variant("allDay", json!(false));
        timed_yearly["yearly"] = json!(true);
        timed_yearly["start"] = json!("2099-01-01T09:00");
        for value in [
            variant("accountId", json!("missing")),
            variant("start", json!("2000-01-01")),
            timed_yearly,
            variant("reminders", json!([40321])),
            variant("title", json!("  ")),
            variant("category", json!("other")),
        ] {
            assert!(f.service.create(value).await.is_err());
        }
        assert_eq!(f.provider.count(|c| matches!(c, Call::Create(..))), 0);
    }

    #[tokio::test]
    async fn deletes_only_after_confirmation_and_rejects_reused_tickets() {
        let f = manual();
        let p = f
            .service
            .preview("tasks", "event", "instance")
            .await
            .unwrap();
        assert_eq!(deletes(&f.provider), 0);
        f.service.cancel(p["ticket"].as_str().unwrap());
        assert!(
            f.service
                .confirm(p["ticket"].as_str().unwrap())
                .await
                .unwrap_err()
                .user_message()
                .contains("expired")
        );
        let next = f
            .service
            .preview("tasks", "event", "instance")
            .await
            .unwrap();
        f.service
            .confirm(next["ticket"].as_str().unwrap())
            .await
            .unwrap();
        assert_eq!(
            f.provider.calls().last(),
            Some(&Call::Delete(
                "tasks".into(),
                "event".into(),
                Some("v1".into())
            ))
        );
        assert!(
            f.service
                .confirm(next["ticket"].as_str().unwrap())
                .await
                .unwrap_err()
                .user_message()
                .contains("expired")
        );
    }

    #[tokio::test]
    async fn rejects_stale_confirmation_and_removed_calendars() {
        let f = manual();
        let p = f
            .service
            .preview("tasks", "event", "instance")
            .await
            .unwrap();
        *f.provider.event.lock().unwrap() = json!({ "id": "event", "calendarId": "tasks", "summary": "Test", "etag": "v2", "start": { "date": "2099-01-01" } });
        assert!(
            f.service
                .confirm(p["ticket"].as_str().unwrap())
                .await
                .unwrap_err()
                .user_message()
                .contains("changed")
        );
        let next = f
            .service
            .preview("tasks", "event", "instance")
            .await
            .unwrap();
        f.calendars.lock().unwrap().clear();
        assert!(
            f.service
                .confirm(next["ticket"].as_str().unwrap())
                .await
                .unwrap_err()
                .user_message()
                .contains("removed")
        );
        assert_eq!(deletes(&f.provider), 0);
    }

    #[tokio::test]
    async fn confirms_series_master_and_refuses_read_only() {
        let f = manual();
        f.provider.get_queue.lock().unwrap().push_back(
            json!({ "id": "event", "calendarId": "tasks", "summary": "Test",
            "etag": "v1", "start": { "date": "2099-01-01" }, "recurringEventId": "master" }),
        );
        *f.provider.event.lock().unwrap() = json!({ "id": "master", "calendarId": "tasks", "summary": "Series", "etag": "v1", "start": { "date": "2099-01-01" } });
        let p = f.service.preview("tasks", "event", "series").await.unwrap();
        assert!(p["title"].as_str().unwrap().contains("Entire series"));
        f.service
            .confirm(p["ticket"].as_str().unwrap())
            .await
            .unwrap();
        assert_eq!(
            f.provider.calls().last(),
            Some(&Call::Delete(
                "tasks".into(),
                "master".into(),
                Some("v1".into())
            ))
        );
        f.calendars.lock().unwrap()[0].role = "reader".into();
        assert!(
            f.service
                .preview("tasks", "event", "instance")
                .await
                .unwrap_err()
                .user_message()
                .contains("cannot delete")
        );
    }

    #[tokio::test]
    async fn reports_successful_writes_separately_from_refresh_failures() {
        let f = manual();
        f.refresh_fails.store(true, Ordering::SeqCst);
        let message = f
            .service
            .create(json!({ "accountId": "a", "category": "task", "title": "Test", "start": "2099-01-01",
                "allDay": true, "yearly": false, "reminders": [] }))
            .await
            .unwrap();
        assert!(message.contains("Google saved the change"));
        assert_eq!(f.provider.count(|c| matches!(c, Call::Create(..))), 1);
    }
}

//! Port of src/main/sync/reminders.ts as a pure state machine: `tick(now)`
//! returns what to deliver and when to wake next; the app owns the timer.

use chrono::Timelike;
use chrono_tz::Tz;
use serde::Serialize;
use serde_json::{Number, Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};

use crate::calendar::text;
use crate::error::{Failure, Result};
use crate::settings::Settings;
use crate::time::{self, Iso};

const GRACE_MS: i64 = 30 * 60000;
const HISTORY_MS: i64 = 7 * 86_400_000;

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Reminder {
    pub key: String,
    pub title: String,
    pub event: Value,
    pub fire_at: i64,
    pub missed: bool,
}

/// A JSON number the way `JSON.stringify` writes it (`10`, not `10.0`).
fn js_number(n: f64) -> Value {
    if n.fract() == 0.0 && n.abs() < 9e15 {
        json!(n as i64)
    } else {
        Number::from_f64(n)
            .map(Value::Number)
            .unwrap_or(Value::Null)
    }
}

/// `eventStart`: the instant an event starts, in epoch milliseconds.
pub fn event_start(event: &Value, zone: &str) -> Option<i64> {
    let start_zone = text(event, &["start", "timeZone"]);
    if let Some(dt) = text(event, &["start", "dateTime"]) {
        return time::parse_instant(dt, time::zone(start_zone.unwrap_or(zone)))
            .map(|d| d.timestamp_millis());
    }
    let date = text(event, &["start", "date"])?;
    let z = time::zone(
        start_zone
            .or(text(event, &["calendarZone"]))
            .unwrap_or(zone),
    );
    match time::parse_iso(date, z)? {
        Iso::Date(d) => time::start_of_day(d, z).map(|d| d.timestamp_millis()),
        Iso::Instant(i) => {
            time::start_of_day(time::in_zone(i, z).date_naive(), z).map(|d| d.timestamp_millis())
        }
    }
}

/// `plans`: one reminder per popup offset, plus the meeting heads-up for
/// timed events MISO did not create.
pub fn plans(events: &[Value], settings: &Settings, zone: &str) -> Vec<Reminder> {
    let mut result: Vec<Reminder> = Vec::new();
    for event in events {
        let has_id = event
            .get("id")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty());
        if text(event, &["status"]) == Some("cancelled")
            || !has_id
            || !event.get("start").is_some_and(Value::is_object)
        {
            continue;
        }
        let pet = text(event, &["extendedProperties", "private", "petApp"]) == Some("1");
        let reminders = &event["reminders"];
        let mut offsets: Vec<f64> = if reminders["useDefault"].as_bool() == Some(true) {
            event["defaultOffsets"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_f64)
                .collect()
        } else {
            reminders["overrides"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|r| r["method"] == "popup")
                .map(|r| r["minutes"].as_f64().unwrap_or(0.0))
                .collect()
        };
        let timed = text(event, &["start", "dateTime"]);
        if !pet && timed.is_some() {
            offsets.push(settings.meeting_lead as f64);
            let mut seen = HashSet::new();
            offsets.retain(|o| seen.insert(o.to_bits()));
        }
        let Some(start) = event_start(event, zone) else {
            continue;
        };
        let start_text = timed.or(text(event, &["start", "date"]));
        for offset in offsets {
            let fire_at = start as f64 - offset * 60000.0;
            if !fire_at.is_finite() {
                continue;
            }
            let key = json!([
                event.get("calendarId").cloned().unwrap_or(Value::Null),
                event["id"],
                start_text,
                js_number(offset)
            ]);
            result.push(Reminder {
                key: key.to_string(),
                title: text(event, &["summary"]).unwrap_or("Untitled event").into(),
                event: event.clone(),
                fire_at: fire_at as i64,
                missed: false,
            });
        }
    }
    result.sort_by_key(|r| r.fire_at);
    result
}

/// `inQuietHours`: compare `HH:mm` strings; the window may span midnight.
pub fn in_quiet_hours(hour: u32, minute: u32, start: &str, end: &str) -> bool {
    if start.is_empty() || end.is_empty() || start == end {
        return false;
    }
    let t = format!("{hour:02}:{minute:02}");
    if start < end {
        t.as_str() >= start && t.as_str() < end
    } else {
        t.as_str() >= start || t.as_str() < end
    }
}

#[derive(Debug, Default, PartialEq)]
pub struct Tick {
    pub deliveries: Vec<Reminder>,
    /// The fired history changed and must be persisted.
    pub fired_changed: bool,
    /// Milliseconds until the next tick should run.
    pub next_delay: i64,
}

#[derive(Default)]
pub struct ReminderEngine {
    upcoming: Vec<Reminder>,
    snoozed: Vec<Reminder>,
    fired: BTreeMap<String, f64>,
    active: HashMap<String, Reminder>,
}

impl ReminderEngine {
    pub fn new(fired: BTreeMap<String, f64>) -> Self {
        Self {
            fired,
            ..Default::default()
        }
    }

    pub fn fired(&self) -> &BTreeMap<String, f64> {
        &self.fired
    }

    fn was_fired(&self, key: &str) -> bool {
        self.fired.get(key).is_some_and(|v| *v != 0.0)
    }

    pub fn rebuild(&mut self, events: &[Value], settings: &Settings, zone: &str, now: i64) -> Tick {
        self.upcoming = plans(events, settings, zone);
        self.tick(settings, zone, now)
    }

    pub fn tick(&mut self, settings: &Settings, zone: &str, now: i64) -> Tick {
        let tz: Tz = time::zone(zone);
        let local = time::in_zone(
            chrono::DateTime::from_timestamp_millis(now)
                .unwrap_or_default()
                .fixed_offset(),
            tz,
        );
        // Leave due entries unfired while paused or quiet; the grace window applies when delivery resumes.
        if settings.paused
            || in_quiet_hours(
                local.hour(),
                local.minute(),
                &settings.quiet_start,
                &settings.quiet_end,
            )
        {
            return Tick {
                next_delay: self.delay(now, true),
                ..Default::default()
            };
        }
        let mut tick = Tick::default();
        let due: Vec<Reminder> = self.upcoming.iter().chain(&self.snoozed).cloned().collect();
        for reminder in due {
            if reminder.fire_at > now
                || now - reminder.fire_at > GRACE_MS
                || self.was_fired(&reminder.key)
            {
                continue;
            }
            self.fired.insert(reminder.key.clone(), now as f64);
            let value = Reminder {
                missed: now - reminder.fire_at > 60000,
                ..reminder
            };
            self.active.insert(value.key.clone(), value.clone());
            tick.fired_changed = true;
            tick.deliveries.push(value);
        }
        let cutoff = (now - HISTORY_MS) as f64;
        let before = self.fired.len();
        self.fired.retain(|_, at| *at >= cutoff);
        tick.fired_changed |= self.fired.len() != before;
        self.active.retain(|_, r| (r.fire_at as f64) >= cutoff);
        self.snoozed.retain(|r| r.fire_at >= now - GRACE_MS);
        tick.next_delay = self.delay(now, false);
        tick
    }

    fn delay(&self, now: i64, blocked: bool) -> i64 {
        let mut delay = 60000 - now.rem_euclid(60000);
        if !blocked {
            for r in self.upcoming.iter().chain(&self.snoozed) {
                if !self.was_fired(&r.key) && r.fire_at > now {
                    delay = delay.min(r.fire_at - now);
                }
            }
        }
        delay.max(1)
    }

    /// Returns the delay until the next tick.
    pub fn snooze(&mut self, key: &str, minutes: i64, now: i64) -> Result<i64> {
        if ![5, 15, 60].contains(&minutes) {
            return Err(Failure::msg("Choose a 5, 15 or 60 minute snooze."));
        }
        let source = self
            .active
            .remove(key)
            .ok_or_else(|| Failure::msg("That reminder is no longer active."))?;
        self.snoozed.push(Reminder {
            key: format!("{key}:snooze:{now}"),
            fire_at: now + minutes * 60000,
            missed: false,
            ..source
        });
        Ok(self.delay(now, false))
    }

    pub fn done(&mut self, key: &str) {
        self.active.remove(key);
    }

    /// Returns true when the fired history was reset and must be persisted.
    pub fn clear(&mut self, reset_history: bool) -> bool {
        self.upcoming.clear();
        self.snoozed.clear();
        self.active.clear();
        if reset_history {
            self.fired.clear();
        }
        reset_history
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(iso: &str) -> i64 {
        time::parse_instant(iso, chrono_tz::UTC)
            .unwrap()
            .timestamp_millis()
    }

    fn settings() -> Settings {
        Settings {
            meeting_lead: 10,
            onboarding_completed: true,
            ..Default::default()
        }
    }

    fn event() -> Value {
        json!({ "calendarId": "work", "id": "dentist", "summary": "Dentist", "start": { "dateTime": "2026-10-09T10:00:00+05:30" } })
    }

    // Ported from tests/reminders.test.ts.
    #[test]
    fn all_day_events_use_calendar_zone() {
        let all = json!({ "calendarId": "work", "id": "x", "start": { "date": "2026-10-09" }, "calendarZone": "America/New_York" });
        assert_eq!(
            event_start(&all, "Asia/Kolkata"),
            Some(ms("2026-10-09T00:00:00-04:00"))
        );
    }

    #[test]
    fn distinguishes_repeated_times_at_dst_fall_back() {
        let a = json!({ "start": { "dateTime": "2026-11-01T01:30:00-05:00" } });
        let b = json!({ "start": { "dateTime": "2026-11-01T01:30:00-04:00" } });
        assert_eq!(
            event_start(&a, "UTC").unwrap() - event_start(&b, "UTC").unwrap(),
            3_600_000
        );
    }

    #[test]
    fn meeting_heads_up_but_no_pet_duplicates() {
        assert_eq!(plans(&[event()], &settings(), "UTC").len(), 1);
        let mut pet = event();
        pet["extendedProperties"] = json!({ "private": { "petApp": "1" } });
        pet["reminders"] =
            json!({ "useDefault": false, "overrides": [{ "method": "popup", "minutes": 0 }] });
        let p = plans(&[pet], &settings(), "UTC");
        assert_eq!(p[0].fire_at, event_start(&event(), "UTC").unwrap());
    }

    #[test]
    fn keys_include_calendar_identity_and_match_json_stringify() {
        let mut other = event();
        other["calendarId"] = json!("personal");
        let p = plans(&[event(), other], &settings(), "UTC");
        assert_ne!(p[0].key, p[1].key);
        // JSON.stringify(["work","dentist","2026-10-09T10:00:00+05:30",10])
        assert!(
            p.iter()
                .any(|r| r.key == r#"["work","dentist","2026-10-09T10:00:00+05:30",10]"#)
        );
    }

    #[test]
    fn default_offsets_and_dedup() {
        let mut e = event();
        e["reminders"] = json!({ "useDefault": true });
        e["defaultOffsets"] = json!([10, 30]);
        let p = plans(&[e], &settings(), "UTC");
        assert_eq!(p.len(), 2);
        assert!(p[0].fire_at < p[1].fire_at);
    }

    #[test]
    fn quiet_hours_span_midnight() {
        assert!(in_quiet_hours(23, 0, "22:00", "07:00"));
        assert!(in_quiet_hours(6, 0, "22:00", "07:00"));
        assert!(!in_quiet_hours(12, 0, "22:00", "07:00"));
        assert!(!in_quiet_hours(12, 0, "", "07:00"));
        assert!(in_quiet_hours(12, 30, "12:00", "13:00"));
    }

    #[test]
    fn delivers_once_across_rebuilds_and_restarts_then_snoozes_once() {
        let zone = "Asia/Kolkata";
        let mut now = ms("2026-10-09T09:50:00+05:30");
        let mut engine = ReminderEngine::default();
        let mut deliveries = engine
            .rebuild(&[event()], &settings(), zone, now)
            .deliveries;
        deliveries.extend(engine.tick(&settings(), zone, now).deliveries);
        deliveries.extend(
            engine
                .rebuild(&[event()], &settings(), zone, now)
                .deliveries,
        );
        assert_eq!(deliveries.len(), 1);
        engine.snooze(&deliveries[0].key, 5, now).unwrap();
        now += 5 * 60000;
        deliveries.extend(engine.tick(&settings(), zone, now).deliveries);
        deliveries.extend(engine.tick(&settings(), zone, now).deliveries);
        assert_eq!(deliveries.len(), 2);
        let mut restarted = ReminderEngine::new(engine.fired().clone());
        assert!(
            restarted
                .rebuild(&[event()], &settings(), zone, now)
                .deliveries
                .is_empty()
        );
        assert!(engine.snooze("missing", 5, now).is_err());
        assert!(engine.snooze(&deliveries[1].key, 7, now).is_err());
    }

    #[test]
    fn fires_missed_within_grace_and_ignores_older() {
        let now = ms("2026-10-09T10:10:00+05:30");
        let first = ReminderEngine::default().rebuild(&[event()], &settings(), "Asia/Kolkata", now);
        assert!(first.deliveries[0].missed);
        assert!(first.fired_changed);
        let late = ReminderEngine::default().rebuild(
            &[event()],
            &settings(),
            "Asia/Kolkata",
            now + 31 * 60000,
        );
        assert!(late.deliveries.is_empty());
    }

    #[test]
    fn pause_and_quiet_hours_do_not_consume_keys() {
        let now = ms("2026-10-09T09:50:00+05:30");
        let paused = Settings {
            paused: true,
            ..settings()
        };
        let mut engine = ReminderEngine::default();
        assert!(
            engine
                .rebuild(&[event()], &paused, "Asia/Kolkata", now)
                .deliveries
                .is_empty()
        );
        assert_eq!(
            engine
                .tick(&settings(), "Asia/Kolkata", now)
                .deliveries
                .len(),
            1
        );
        let quiet = Settings {
            quiet_start: "09:00".into(),
            quiet_end: "11:00".into(),
            ..settings()
        };
        let mut engine = ReminderEngine::default();
        assert!(
            engine
                .rebuild(&[event()], &quiet, "Asia/Kolkata", now)
                .deliveries
                .is_empty()
        );
    }

    #[test]
    fn wakes_exactly_at_the_deadline_or_each_minute_when_idle() {
        let now = ms("2026-10-09T00:00:00Z");
        let s = Settings {
            meeting_lead: 0,
            ..settings()
        };
        let soon = json!({ "calendarId": "work", "id": "x", "start": { "dateTime": "2026-10-09T00:00:05Z" } });
        let mut engine = ReminderEngine::default();
        let t = engine.rebuild(&[soon], &s, "UTC", now);
        assert_eq!(t.next_delay, 5000);
        assert!(engine.tick(&s, "UTC", now + 4999).deliveries.is_empty());
        assert_eq!(engine.tick(&s, "UTC", now + 5000).deliveries.len(), 1);
        let mut idle = ReminderEngine::default();
        assert_eq!(idle.tick(&s, "UTC", now).next_delay, 60000);
        assert_eq!(idle.tick(&s, "UTC", now + 1000).next_delay, 59000);
    }

    #[test]
    fn history_older_than_a_week_is_pruned() {
        let now = ms("2026-10-09T00:00:00Z");
        let mut fired = BTreeMap::new();
        fired.insert("old".to_string(), (now - HISTORY_MS - 1) as f64);
        fired.insert("new".to_string(), now as f64);
        let mut engine = ReminderEngine::new(fired);
        assert!(engine.tick(&settings(), "UTC", now).fired_changed);
        assert_eq!(engine.fired().keys().collect::<Vec<_>>(), vec!["new"]);
        assert!(engine.clear(true));
        assert!(engine.fired().is_empty());
    }
}

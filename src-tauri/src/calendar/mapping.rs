//! Port of src/main/calendar/mapping.ts.

use regex::Regex;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::sync::LazyLock;

use super::text;
use crate::error::{Failure, Result};
use crate::nlu::schema::Intent;
use crate::time::{self, Iso};

pub fn all_day_offset(days: i64, hour: i64) -> Result<i64> {
    let offset = days * 1440 - hour * 60;
    if !(0..=40320).contains(&offset) {
        return Err(Failure::msg(
            "Use a separate timed reminder for this lead. Google allows reminders between midnight and four weeks before.",
        ));
    }
    Ok(offset)
}

pub fn explicit_reminders(offsets: &[i64]) -> Result<Value> {
    if offsets.len() > 5 || offsets.iter().any(|n| !(0..=40320).contains(n)) {
        return Err(Failure::msg(
            "Google supports at most five reminders, up to four weeks before. Create a separate dated reminder for longer leads.",
        ));
    }
    let mut seen = BTreeSet::new();
    let overrides: Vec<Value> = offsets
        .iter()
        .filter(|n| seen.insert(**n))
        .map(|minutes| json!({ "method": "popup", "minutes": minutes }))
        .collect();
    Ok(json!({ "useDefault": false, "overrides": overrides }))
}

static HAS_OFFSET: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:Z|[+-]\d{2}(?::?\d{2})?)$").unwrap());

/// `eventTimes`: Google start/end objects that also clear the other form.
pub fn event_times(
    start: &str,
    all_day: bool,
    zone: &str,
    duration_minutes: f64,
) -> Result<(Value, Value)> {
    let tz = time::zone(zone);
    let inconsistent =
        || Failure::msg("The event date and time are inconsistent. Please rephrase.");
    if all_day != time::is_date(start) {
        return Err(inconsistent());
    }
    match time::parse_iso(start, tz).ok_or_else(inconsistent)? {
        Iso::Date(date) => {
            let end = date.succ_opt().ok_or_else(inconsistent)?;
            Ok((
                json!({ "date": start, "dateTime": null, "timeZone": null }),
                json!({ "date": time::to_iso_date(end), "dateTime": null, "timeZone": null }),
            ))
        }
        Iso::Instant(begin) => {
            let mut end = time::plus_minutes(begin, duration_minutes);
            if !HAS_OFFSET.is_match(start) {
                end = time::in_zone(end, tz);
            }
            Ok((
                json!({ "date": null, "dateTime": time::to_iso(begin), "timeZone": zone }),
                json!({ "date": null, "dateTime": time::to_iso(end), "timeZone": zone }),
            ))
        }
    }
}

pub fn truncate_utf16(s: &str, max: usize) -> String {
    let mut units = 0;
    s.chars()
        .take_while(|c| {
            units += c.len_utf16();
            units <= max
        })
        .collect()
}

pub fn create_payload(intent: &Intent, sentence: &str, zone: &str) -> Result<Value> {
    let start = intent
        .start
        .as_deref()
        .filter(|_| !intent.title.trim().is_empty());
    let Some(start) = start else {
        return Err(Failure::msg("What should I call it, and when is it due?"));
    };
    let (s, e) = event_times(
        start,
        intent.all_day,
        zone,
        intent.duration_minutes.unwrap_or(15) as f64,
    )?;
    let mut payload = json!({
        "summary": intent.title.trim(),
        "start": s,
        "end": e,
        "reminders": explicit_reminders(&intent.reminders_minutes_before)?,
        "extendedProperties": { "private": {
            "petApp": "1",
            "petCategory": intent.category,
            "petCreatedFrom": truncate_utf16(sentence, 1000),
        }},
    });
    if let Some(r) = &intent.recurrence {
        payload["recurrence"] = json!([r]);
    }
    Ok(payload)
}

pub fn update_payload(intent: &Intent, event: &Value, zone: &str) -> Result<Value> {
    let c = &intent.changes;
    let mut payload = serde_json::Map::new();
    if let Some(title) = &c.title {
        payload.insert("summary".into(), json!(title));
    }
    if let Some(start) = &c.start {
        let all_day = c.all_day.unwrap_or_else(|| time::is_date(start));
        let instant =
            |path: &[&str]| text(event, path).and_then(|v| time::parse_iso(v, chrono_tz::UTC));
        let duration = match (
            instant(&["start", "dateTime"]),
            instant(&["end", "dateTime"]),
        ) {
            (Some(Iso::Instant(a)), Some(Iso::Instant(b))) => {
                (b - a).num_milliseconds() as f64 / 60000.0
            }
            _ => 15.0,
        };
        let (s, e) = event_times(
            start,
            all_day,
            zone,
            if duration > 0.0 { duration } else { 15.0 },
        )?;
        payload.insert("start".into(), s);
        payload.insert("end".into(), e);
    } else if c.all_day.is_some() {
        return Err(Failure::msg(
            "Give a date or time when changing an event between all-day and timed.",
        ));
    }
    if let Some(recurrence) = &c.recurrence {
        payload.insert(
            "recurrence".into(),
            json!(recurrence.iter().collect::<Vec<_>>()),
        );
    }
    if let Some(reminders) = &c.reminders_minutes_before {
        payload.insert("reminders".into(), explicit_reminders(reminders)?);
    }
    if payload.is_empty() {
        return Err(Failure::msg("What would you like to change?"));
    }
    Ok(Value::Object(payload))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nlu::schema::sample;

    // Ported from tests/reminders.test.ts ("calendar time math").
    #[test]
    fn all_day_offsets_follow_google_rules() {
        assert_eq!(all_day_offset(2, 9).unwrap(), 2340);
        assert!(all_day_offset(0, 9).is_err());
        assert!(all_day_offset(30, 9).is_err());
    }

    #[test]
    fn all_day_end_is_exclusive_and_patches_clear_other_form() {
        let (_, end) = event_times("2026-10-31", true, "Asia/Kolkata", 15.0).unwrap();
        assert_eq!(
            end,
            json!({ "date": "2026-11-01", "dateTime": null, "timeZone": null })
        );
        let (start, _) = event_times("2026-10-31", true, "UTC", 15.0).unwrap();
        assert!(start["dateTime"].is_null());
        let (start, end) = event_times("2026-10-31T16:00:00Z", false, "UTC", 15.0).unwrap();
        assert!(start["date"].is_null());
        assert_eq!(start["dateTime"], "2026-10-31T16:00:00.000Z");
        assert_eq!(end["dateTime"], "2026-10-31T16:15:00.000Z");
        assert!(event_times("2026-10-31", false, "UTC", 15.0).is_err());
    }

    #[test]
    fn local_times_use_the_zone_and_keep_explicit_offsets() {
        let (s, e) = event_times("2026-11-01T01:00", false, "America/New_York", 120.0).unwrap();
        assert_eq!(s["dateTime"], "2026-11-01T01:00:00.000-04:00");
        assert_eq!(e["dateTime"], "2026-11-01T02:00:00.000-05:00");
        let (s, _) = event_times("2026-12-16T10:00:00+05:30", false, "UTC", 15.0).unwrap();
        assert_eq!(s["dateTime"], "2026-12-16T10:00:00.000+05:30");
        assert_eq!(s["timeZone"], "UTC");
    }

    #[test]
    fn explicit_reminders_dedupe_and_validate() {
        let r = explicit_reminders(&[0, 10, 10]).unwrap();
        assert_eq!(r["overrides"].as_array().unwrap().len(), 2);
        assert!(explicit_reminders(&[40321]).is_err());
        assert!(explicit_reminders(&[1, 2, 3, 4, 5, 6]).is_err());
    }

    #[test]
    fn create_payload_marks_pet_events() {
        let intent = sample(json!({ "recurrence": "RRULE:FREQ=DAILY" }));
        let p = create_payload(&intent, "dentist tomorrow", "Asia/Kolkata").unwrap();
        assert_eq!(p["summary"], "Dentist");
        assert_eq!(p["recurrence"], json!(["RRULE:FREQ=DAILY"]));
        assert_eq!(p["extendedProperties"]["private"]["petApp"], "1");
        assert_eq!(p["extendedProperties"]["private"]["petCategory"], "task");
        let untitled = sample(json!({ "title": " " }));
        assert!(create_payload(&untitled, "x", "UTC").is_err());
    }

    #[test]
    fn update_payload_keeps_duration_and_requires_a_change() {
        let event = json!({
            "start": { "dateTime": "2099-01-01T09:00:00Z" },
            "end": { "dateTime": "2099-01-01T10:30:00Z" },
        });
        let intent =
            sample(json!({ "action": "update", "changes": { "start": "2099-01-02T09:00:00Z" } }));
        let p = update_payload(&intent, &event, "UTC").unwrap();
        assert_eq!(p["end"]["dateTime"], "2099-01-02T10:30:00.000Z");
        let none = sample(json!({ "action": "update" }));
        assert!(
            update_payload(&none, &event, "UTC")
                .unwrap_err()
                .user_message()
                .contains("What would you like")
        );
        let flip = sample(json!({ "action": "update", "changes": { "all_day": true } }));
        assert!(update_payload(&flip, &event, "UTC").is_err());
        let clear = sample(json!({ "action": "update", "changes": { "recurrence": null } }));
        assert_eq!(
            update_payload(&clear, &event, "UTC").unwrap()["recurrence"],
            json!([])
        );
    }
}

//! Port of src/main/nlu/schema.ts: strict validation of model output.

use regex::Regex;
use serde_json::{Map, Value};
use std::sync::LazyLock;

use crate::error::{Failure, Result};
use crate::time::{self, Iso};

/// Gemini structured-output schema, generated from the Electron zod schema.
pub const INTENT_JSON_SCHEMA: &str = include_str!("intent-schema.json");

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Changes {
    pub title: Option<String>,
    pub start: Option<String>,
    pub all_day: Option<bool>,
    /// `Some(None)` clears recurrence.
    pub recurrence: Option<Option<String>>,
    pub reminders_minutes_before: Option<Vec<i64>>,
}

impl Changes {
    pub fn is_empty(&self) -> bool {
        self == &Changes::default()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Intent {
    pub action: String,
    pub category: String,
    pub title: String,
    pub start: Option<String>,
    pub duration_minutes: Option<i64>,
    pub all_day: bool,
    pub recurrence: Option<String>,
    pub reminders_minutes_before: Vec<i64>,
    pub target_query: String,
    pub changes: Changes,
    pub confidence: f64,
    pub clarification_needed: Option<String>,
}

static START_INSTANT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\d{4}-\d{2}-\d{2}T.*(?:Z|[+-]\d{2}:\d{2})$").unwrap());
static RRULE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^RRULE:[A-Z0-9=,;+-]+$").unwrap());

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// `start` refinement: a real date, or a datetime with an explicit offset.
pub fn valid_start(s: &str) -> bool {
    if time::is_date(s) {
        matches!(time::parse_iso(s, chrono_tz::UTC), Some(Iso::Date(_)))
    } else {
        START_INSTANT.is_match(s)
            && matches!(time::parse_iso(s, chrono_tz::UTC), Some(Iso::Instant(_)))
    }
}

pub fn valid_recurrence(s: &str) -> bool {
    if utf16_len(s) > 250 || !RRULE.is_match(s) {
        return false;
    }
    match s[6..].parse::<rrule::RRule<rrule::Unvalidated>>() {
        Ok(rule) => rule.get_freq() != rrule::Frequency::Secondly,
        Err(_) => false,
    }
}

type Obj = Map<String, Value>;

fn string(o: &Obj, key: &str, max: usize) -> Option<String> {
    let s = o.get(key)?.as_str()?;
    (utf16_len(s) <= max).then(|| s.to_string())
}

fn int(v: &Value, min: i64, max: i64) -> Option<i64> {
    let n = v.as_f64()?;
    (n.fract() == 0.0 && n >= min as f64 && n <= max as f64).then_some(n as i64)
}

fn offsets(v: &Value) -> Option<Vec<i64>> {
    let a = v.as_array()?;
    if a.len() > 5 {
        return None;
    }
    a.iter().map(|n| int(n, 0, 525600)).collect()
}

fn nullable<T>(o: &Obj, key: &str, f: impl Fn(&Value) -> Option<T>) -> Option<Option<T>> {
    match o.get(key)? {
        Value::Null => Some(None),
        v => f(v).map(Some),
    }
}

fn enumeration(o: &Obj, key: &str, allowed: &[&str]) -> Option<String> {
    let s = o.get(key)?.as_str()?;
    allowed.contains(&s).then(|| s.to_string())
}

fn changes(v: &Value) -> Option<Changes> {
    let o = v.as_object()?;
    const KEYS: [&str; 5] = [
        "title",
        "start",
        "all_day",
        "recurrence",
        "reminders_minutes_before",
    ];
    if o.keys().any(|k| !KEYS.contains(&k.as_str())) {
        return None;
    }
    let mut c = Changes::default();
    if let Some(t) = o.get("title") {
        let t = t.as_str()?.trim();
        if t.is_empty() || utf16_len(t) > 300 {
            return None;
        }
        c.title = Some(t.to_string());
    }
    if let Some(s) = o.get("start") {
        let s = s.as_str()?;
        if !valid_start(s) {
            return None;
        }
        c.start = Some(s.to_string());
    }
    if let Some(b) = o.get("all_day") {
        c.all_day = Some(b.as_bool()?);
    }
    if o.contains_key("recurrence") {
        c.recurrence = Some(nullable(o, "recurrence", |v| {
            v.as_str().filter(|s| valid_recurrence(s)).map(String::from)
        })?);
    }
    if let Some(r) = o.get("reminders_minutes_before") {
        c.reminders_minutes_before = Some(offsets(r)?);
    }
    Some(c)
}

/// `intentSchema.parse` for a JSON value; `None` on any violation.
pub fn validate(value: &Value) -> Option<Intent> {
    let o = value.as_object()?;
    const REQUIRED: [&str; 11] = [
        "action",
        "category",
        "title",
        "start",
        "all_day",
        "recurrence",
        "reminders_minutes_before",
        "target_query",
        "changes",
        "confidence",
        "clarification_needed",
    ];
    if REQUIRED.iter().any(|k| !o.contains_key(*k))
        || o.keys()
            .any(|k| !REQUIRED.contains(&k.as_str()) && k != "duration_minutes")
    {
        return None;
    }
    let intent = Intent {
        action: enumeration(
            o,
            "action",
            &["create", "update", "delete", "query", "unknown"],
        )?,
        category: enumeration(o, "category", &["task", "date", "reminder"])?,
        title: string(o, "title", 300)?,
        start: nullable(o, "start", |v| {
            v.as_str().filter(|s| valid_start(s)).map(String::from)
        })?,
        duration_minutes: match o.get("duration_minutes") {
            None => None,
            Some(v) => Some(int(v, 1, 10080)?),
        },
        all_day: o.get("all_day")?.as_bool()?,
        recurrence: nullable(o, "recurrence", |v| {
            v.as_str().filter(|s| valid_recurrence(s)).map(String::from)
        })?,
        reminders_minutes_before: offsets(o.get("reminders_minutes_before")?)?,
        target_query: string(o, "target_query", 300)?,
        changes: changes(o.get("changes")?)?,
        confidence: o
            .get("confidence")?
            .as_f64()
            .filter(|c| (0.0..=1.0).contains(c))?,
        clarification_needed: nullable(o, "clarification_needed", |v| {
            v.as_str().filter(|s| utf16_len(s) <= 500).map(String::from)
        })?,
    };
    if let Some(start) = &intent.start {
        if intent.all_day != time::is_date(start) {
            return None;
        }
    }
    if let (Some(start), Some(all_day)) = (&intent.changes.start, intent.changes.all_day) {
        if all_day != time::is_date(start) {
            return None;
        }
    }
    Some(intent)
}

/// `parseIntent`: strip code fences, parse JSON, validate.
pub fn parse_intent(text: &str) -> Result<Intent> {
    static FENCE_OPEN: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^```(?:json)?\s*").unwrap());
    static FENCE_CLOSE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s*```$").unwrap());
    let clean = FENCE_OPEN.replace(text.trim(), "");
    let clean = FENCE_CLOSE.replace(&clean, "");
    serde_json::from_str::<Value>(&clean)
        .ok()
        .as_ref()
        .and_then(validate)
        .ok_or_else(|| Failure::msg("I could not safely understand that. Please rephrase with a title and date or time."))
}

#[cfg(test)]
pub fn sample(overrides: Value) -> Intent {
    let mut base = serde_json::json!({
        "action": "create", "category": "task", "title": "Dentist",
        "start": "2099-01-01T09:00:00+05:30", "all_day": false, "recurrence": null,
        "reminders_minutes_before": [0], "target_query": "", "changes": {},
        "confidence": 0.95, "clarification_needed": null
    });
    for (k, v) in overrides.as_object().unwrap() {
        base[k] = v.clone();
    }
    validate(&base).expect("valid sample intent")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn base() -> Value {
        json!({
            "action": "create", "category": "date", "title": "Ravi's birthday",
            "start": "2027-03-14", "all_day": true, "recurrence": "RRULE:FREQ=YEARLY",
            "reminders_minutes_before": [2340], "target_query": "", "changes": {},
            "confidence": 0.9, "clarification_needed": null
        })
    }

    fn with(key: &str, value: Value) -> Value {
        let mut v = base();
        v[key] = value;
        v
    }

    #[test]
    fn accepts_valid_intents_and_code_fences() {
        let parsed = parse_intent(&format!("```json\n{}\n```", base())).unwrap();
        assert_eq!(parsed.recurrence.as_deref(), Some("RRULE:FREQ=YEARLY"));
        assert_eq!(parsed.reminders_minutes_before, vec![2340]);
        assert!(validate(&with("reminders_minutes_before", json!([2340.0]))).is_some());
        let mut timed = base();
        timed["start"] = json!("2027-03-14T09:00:00+05:30");
        timed["all_day"] = json!(false);
        assert!(validate(&timed).is_some());
    }

    #[test]
    fn rejects_unsafe_or_inconsistent_output() {
        let mut missing = base();
        missing
            .as_object_mut()
            .unwrap()
            .remove("clarification_needed");
        assert!(validate(&missing).is_none());
        assert!(validate(&with("calendarId", json!("x"))).is_none());
        assert!(validate(&with("all_day", json!(false))).is_none());
        assert!(validate(&with("start", json!("2027-03-14T09:00:00"))).is_none());
        assert!(validate(&with("start", json!("2027-02-30"))).is_none());
        assert!(validate(&with("recurrence", json!("RRULE:FREQ=SECONDLY"))).is_none());
        assert!(validate(&with("recurrence", json!("FREQ=YEARLY"))).is_none());
        assert!(validate(&with("reminders_minutes_before", json!([1, 2, 3, 4, 5, 6]))).is_none());
        assert!(validate(&with("reminders_minutes_before", json!([1.5]))).is_none());
        assert!(validate(&with("changes", json!({"calendarId": "x"}))).is_none());
        assert!(validate(&with("changes", json!({"title": "  "}))).is_none());
        assert!(validate(&with("confidence", json!(1.2))).is_none());
        assert!(validate(&with("duration_minutes", json!(0))).is_none());
        assert!(parse_intent("not json").is_err());
    }

    #[test]
    fn change_titles_are_trimmed_and_recurrence_can_be_cleared() {
        let parsed = validate(&with(
            "changes",
            json!({"title": "  New  ", "recurrence": null, "start": "2027-03-15"}),
        ))
        .unwrap();
        assert_eq!(parsed.changes.title.as_deref(), Some("New"));
        assert_eq!(parsed.changes.recurrence, Some(None));
        assert!(
            validate(&with(
                "changes",
                json!({"start": "2027-03-15", "all_day": false})
            ))
            .is_none()
        );
    }

    #[test]
    fn schema_matches_electron_export() {
        let schema: Value = serde_json::from_str(INTENT_JSON_SCHEMA).unwrap();
        assert_eq!(schema["additionalProperties"], json!(false));
        assert!(schema["properties"]["changes"].is_object());
        assert!(schema.get("$schema").is_none());
    }
}

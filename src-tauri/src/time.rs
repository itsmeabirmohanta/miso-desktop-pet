//! Date/time helpers matching the luxon behaviour the Electron build relied on.

use chrono::{
    DateTime, Duration, FixedOffset, NaiveDate, NaiveDateTime, NaiveTime, Offset, TimeZone, Utc,
};
use chrono_tz::Tz;
use regex::Regex;
use std::sync::LazyLock;

static ISO: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(\d{4})-(\d{2})-(\d{2})(?:[T ](\d{2}):(\d{2})(?::(\d{2})(?:[.,](\d{1,9}))?)?)?(Z|[+-]\d{2}(?::?\d{2})?)?$",
    )
    .unwrap()
});
static DATE_ONLY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d{4}-\d{2}-\d{2}$").unwrap());

/// `/^\d{4}-\d{2}-\d{2}$/`
pub fn is_date(value: &str) -> bool {
    DATE_ONLY.is_match(value)
}

/// The system IANA time zone (luxon `DateTime.local().zoneName`).
pub fn local_zone_name() -> String {
    iana_time_zone::get_timezone()
        .ok()
        .filter(|z| z.parse::<Tz>().is_ok())
        .unwrap_or_else(|| "UTC".into())
}

pub fn zone(name: &str) -> Tz {
    name.parse().unwrap_or(Tz::UTC)
}

pub fn local_zone() -> Tz {
    zone(&local_zone_name())
}

pub fn now_millis() -> i64 {
    Utc::now().timestamp_millis()
}

/// A parsed ISO value: either a calendar date or an instant with its offset.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Iso {
    Date(NaiveDate),
    Instant(DateTime<FixedOffset>),
}

fn offset_of(text: &str) -> Option<FixedOffset> {
    if text == "Z" {
        return FixedOffset::east_opt(0);
    }
    let sign = if text.starts_with('-') { -1 } else { 1 };
    let digits: String = text[1..].chars().filter(char::is_ascii_digit).collect();
    let hours: i32 = digits.get(0..2)?.parse().ok()?;
    let minutes: i32 = digits
        .get(2..4)
        .map(|m| m.parse().unwrap_or(0))
        .unwrap_or(0);
    if hours > 23 || minutes > 59 {
        return None;
    }
    FixedOffset::east_opt(sign * (hours * 3600 + minutes * 60))
}

/// Parse like luxon `DateTime.fromISO(value, { zone, setZone: true })`: an
/// explicit offset is kept; a local time is interpreted in `zone`; a bare
/// date stays a date. Nonexistent local times (DST gaps) are rejected.
pub fn parse_iso(value: &str, zone: Tz) -> Option<Iso> {
    let c = ISO.captures(value.trim())?;
    let num = |i: usize| {
        c.get(i)
            .map(|m| m.as_str().parse::<u32>().ok())
            .unwrap_or(Some(0))
    };
    let date = NaiveDate::from_ymd_opt(c[1].parse().ok()?, num(2)?, num(3)?)?;
    if c.get(4).is_none() {
        return match c.get(8) {
            None => Some(Iso::Date(date)),
            // A date with an offset is midnight at that offset.
            Some(o) => Some(Iso::Instant(
                offset_of(o.as_str())?
                    .from_local_datetime(&date.and_hms_opt(0, 0, 0)?)
                    .single()?,
            )),
        };
    }
    let nanos = c
        .get(7)
        .map(|m| {
            let mut digits = m.as_str().to_string();
            digits.truncate(9);
            while digits.len() < 9 {
                digits.push('0');
            }
            digits.parse::<u32>().ok()
        })
        .unwrap_or(Some(0))?;
    let time = NaiveTime::from_hms_nano_opt(num(4)?, num(5)?, num(6)?, nanos)?;
    let local = NaiveDateTime::new(date, time);
    let instant = match c.get(8) {
        Some(o) => offset_of(o.as_str())?
            .from_local_datetime(&local)
            .single()?,
        None => {
            let dt = zone.from_local_datetime(&local).earliest()?;
            dt.with_timezone(&dt.offset().fix())
        }
    };
    Some(Iso::Instant(instant))
}

/// Parse an instant or date as an instant (`DateTime.fromISO(v, {zone})`);
/// dates become midnight in `zone`.
pub fn parse_instant(value: &str, zone: Tz) -> Option<DateTime<FixedOffset>> {
    match parse_iso(value, zone)? {
        Iso::Instant(i) => Some(i),
        Iso::Date(d) => start_of_day(d, zone),
    }
}

pub fn start_of_day(date: NaiveDate, zone: Tz) -> Option<DateTime<FixedOffset>> {
    let dt = zone
        .from_local_datetime(&date.and_hms_opt(0, 0, 0)?)
        .earliest()
        .or_else(|| {
            // Midnight skipped by DST: luxon moves forward to the first valid time.
            zone.from_local_datetime(&date.and_hms_opt(1, 0, 0)?)
                .earliest()
        })?;
    Some(dt.with_timezone(&dt.offset().fix()))
}

/// luxon `toISO()`: milliseconds and a `±HH:MM` offset, `Z` for UTC.
pub fn to_iso(dt: DateTime<FixedOffset>) -> String {
    let base = dt.format("%Y-%m-%dT%H:%M:%S%.3f").to_string();
    if dt.offset().local_minus_utc() == 0 {
        format!("{base}Z")
    } else {
        format!("{base}{}", dt.format("%:z"))
    }
}

pub fn to_iso_date(date: NaiveDate) -> String {
    date.format("%Y-%m-%d").to_string()
}

pub fn in_zone(dt: DateTime<FixedOffset>, zone: Tz) -> DateTime<FixedOffset> {
    let z = dt.with_timezone(&zone);
    z.with_timezone(&z.offset().fix())
}

pub fn now_in(zone: Tz) -> DateTime<FixedOffset> {
    in_zone(Utc::now().fixed_offset(), zone)
}

/// luxon `plus({ days })`: calendar days in `zone` (DST aware).
pub fn plus_days(dt: DateTime<FixedOffset>, days: i64, zone: Tz) -> DateTime<FixedOffset> {
    let local = dt.with_timezone(&zone).naive_local();
    let moved = if days >= 0 {
        local.checked_add_days(chrono::Days::new(days as u64))
    } else {
        local.checked_sub_days(chrono::Days::new(days.unsigned_abs()))
    }
    .unwrap_or(local);
    zone.from_local_datetime(&moved)
        .earliest()
        .or_else(|| {
            zone.from_local_datetime(&(moved + Duration::hours(1)))
                .earliest()
        })
        .map(|d| d.with_timezone(&d.offset().fix()))
        .unwrap_or(dt)
}

/// luxon `plus({ months })` in `zone`, clamping to the month's last day.
pub fn plus_months(dt: DateTime<FixedOffset>, months: u32, zone: Tz) -> DateTime<FixedOffset> {
    let local = dt.with_timezone(&zone).naive_local();
    let moved = local
        .checked_add_months(chrono::Months::new(months))
        .unwrap_or(local);
    zone.from_local_datetime(&moved)
        .earliest()
        .or_else(|| {
            zone.from_local_datetime(&(moved + Duration::hours(1)))
                .earliest()
        })
        .map(|d| d.with_timezone(&d.offset().fix()))
        .unwrap_or(dt)
}

/// Add minutes the way luxon `plus({ minutes })` does (absolute time).
pub fn plus_minutes(dt: DateTime<FixedOffset>, minutes: f64) -> DateTime<FixedOffset> {
    dt + Duration::milliseconds((minutes * 60000.0).round() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_like_luxon() {
        let z = zone("Asia/Kolkata");
        assert_eq!(
            parse_iso("2026-03-14", z),
            Some(Iso::Date(NaiveDate::from_ymd_opt(2026, 3, 14).unwrap()))
        );
        let Some(Iso::Instant(i)) = parse_iso("2026-12-16T10:00:00+05:30", z) else {
            panic!()
        };
        assert_eq!(to_iso(i), "2026-12-16T10:00:00.000+05:30");
        let Some(Iso::Instant(i)) = parse_iso("2026-12-16T10:00", z) else {
            panic!()
        };
        assert_eq!(to_iso(i), "2026-12-16T10:00:00.000+05:30");
        let Some(Iso::Instant(i)) = parse_iso("2026-12-16T04:30:00.5Z", z) else {
            panic!()
        };
        assert_eq!(to_iso(i), "2026-12-16T04:30:00.500Z");
        assert!(parse_iso("2026-02-30", z).is_none());
        assert!(parse_iso("tomorrow", z).is_none());
    }

    #[test]
    fn dst_gap_is_rejected_and_midnight_respects_zone() {
        let ny = zone("America/New_York");
        assert!(parse_iso("2026-03-08T02:30", ny).is_none());
        let d = start_of_day(NaiveDate::from_ymd_opt(2026, 7, 1).unwrap(), ny).unwrap();
        assert_eq!(to_iso(d), "2026-07-01T00:00:00.000-04:00");
    }
}

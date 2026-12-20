//! Minimal UTC timestamp helpers.
//!
//! The workspace deliberately keeps dependencies light, so instead of pulling
//! in a date-time crate this module implements the proleptic Gregorian
//! conversions (Howard Hinnant's civil-date algorithms) needed to produce and
//! parse ISO-8601 UTC timestamps. The produced format matches Python's
//! `datetime.now(timezone.utc).isoformat()`: microsecond precision with a
//! `+00:00` offset.

use std::time::{SystemTime, UNIX_EPOCH};

/// Seconds in one day.
const SECS_PER_DAY: i64 = 86_400;

/// Convert a count of days since 1970-01-01 into a `(year, month, day)` triple.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64; // [0, 146096]
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32; // [1, 31]
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32; // [1, 12]
    (if month <= 2 { year + 1 } else { year }, month, day)
}

/// Convert a proleptic Gregorian date into days since 1970-01-01.
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = (year - era * 400) as u64; // [0, 399]
    let mp = if month > 2 { month - 3 } else { month + 9 } as u64;
    let doy = (153 * mp + 2) / 5 + u64::from(day) - 1; // [0, 365]
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

/// Format seconds/microseconds since the Unix epoch as an ISO-8601 UTC string.
pub fn format_iso_utc(epoch_secs: i64, micros: u32) -> String {
    let days = epoch_secs.div_euclid(SECS_PER_DAY);
    let secs_of_day = epoch_secs.rem_euclid(SECS_PER_DAY);
    let (year, month, day) = civil_from_days(days);
    let hour = secs_of_day / 3_600;
    let minute = (secs_of_day % 3_600) / 60;
    let second = secs_of_day % 60;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{micros:06}+00:00")
}

/// Current UTC time in the Python-compatible ISO-8601 format.
pub fn now_iso() -> String {
    let (secs, micros) = unix_now();
    format_iso_utc(secs, micros)
}

/// Seconds and microseconds since the Unix epoch.
fn unix_now() -> (i64, u32) {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(duration) => (duration.as_secs() as i64, duration.subsec_micros()),
        Err(_) => (0, 0),
    }
}

/// Whole seconds since the Unix epoch.
pub fn unix_now_seconds() -> i64 {
    unix_now().0
}

/// Parse an ISO-8601 timestamp into seconds since the Unix epoch.
///
/// Accepted shape: `YYYY-MM-DD[T ]HH:MM:SS[.fraction][Z|±HH:MM|±HHMM]`.
/// A missing offset is interpreted as UTC, mirroring how SQLite stores the
/// timestamps produced by this crate. Returns `None` for malformed input.
pub fn parse_iso_timestamp(value: &str) -> Option<i64> {
    let value = value.trim();
    let (date_part, rest) = value.split_once(['T', ' '])?;
    let mut date_iter = date_part.split('-');
    let year: i64 = date_iter.next()?.parse().ok()?;
    let month: u32 = date_iter.next()?.parse().ok()?;
    let day: u32 = date_iter.next()?.parse().ok()?;
    if date_iter.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }

    // Split the time from an optional trailing offset.
    let (time_part, offset_secs) = if let Some(stripped) = rest.strip_suffix('Z') {
        (stripped, 0_i64)
    } else if let Some((time, offset)) = split_offset(rest) {
        (time, offset)
    } else {
        (rest, 0_i64)
    };

    let mut time_iter = time_part.split(':');
    let hour: i64 = time_iter.next()?.parse().ok()?;
    let minute: i64 = time_iter.next()?.parse().ok()?;
    let second_part = time_iter.next()?;
    if time_iter.next().is_some() {
        return None;
    }
    let second_str = second_part
        .split_once('.')
        .map_or(second_part, |(whole, _)| whole);
    let second: i64 = second_str.parse().ok()?;
    if !(0..24).contains(&hour) || !(0..60).contains(&minute) || !(0..=60).contains(&second) {
        return None;
    }

    let days = days_from_civil(year, month, day);
    Some(days * SECS_PER_DAY + hour * 3_600 + minute * 60 + second - offset_secs)
}

/// Split a trailing `+HH:MM` / `-HHMM` offset off a time string.
fn split_offset(time: &str) -> Option<(&str, i64)> {
    // Search from the right so the date-independent time part stays intact.
    let (idx, sign) = time
        .char_indices()
        .rev()
        .find_map(|(idx, ch)| (ch == '+' || ch == '-').then_some((idx, ch)))?;
    let (time_part, offset_part) = time.split_at(idx);
    let offset_body = &offset_part[1..];
    let (hours, minutes) = offset_body.split_once(':').map_or_else(
        || {
            if offset_body.len() == 4 {
                Some((&offset_body[..2], &offset_body[2..]))
            } else {
                None
            }
        },
        |(h, m)| Some((h, m)),
    )?;
    let hours: i64 = hours.parse().ok()?;
    let minutes: i64 = minutes.parse().ok()?;
    let magnitude = hours * 3_600 + minutes * 60;
    Some((time_part, if sign == '-' { -magnitude } else { magnitude }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn epoch_formats_to_iso() {
        assert_eq!(format_iso_utc(0, 0), "1970-01-01T00:00:00.000000+00:00");
        assert_eq!(
            format_iso_utc(1_700_000_000, 123_456),
            "2023-11-14T22:13:20.123456+00:00"
        );
    }

    #[test]
    fn leap_days_are_handled() {
        // 2024-02-29 is a leap day.
        let parsed = parse_iso_timestamp("2024-02-29T12:00:00+00:00").unwrap();
        assert_eq!(
            format_iso_utc(parsed, 0),
            "2024-02-29T12:00:00.000000+00:00"
        );
    }

    #[test]
    fn parse_roundtrips_formatted_values() {
        for epoch in [0_i64, 1_700_000_000, 1_800_000_000, -86_400] {
            let text = format_iso_utc(epoch, 0);
            assert_eq!(parse_iso_timestamp(&text), Some(epoch), "{text}");
        }
    }

    #[test]
    fn offsets_are_normalized_to_utc() {
        let utc = parse_iso_timestamp("2026-12-20T12:00:00+00:00").unwrap();
        assert_eq!(parse_iso_timestamp("2026-12-20T14:00:00+02:00"), Some(utc));
        assert_eq!(parse_iso_timestamp("2026-12-20T07:00:00-0500"), Some(utc));
        assert_eq!(parse_iso_timestamp("2026-12-20T12:00:00Z"), Some(utc));
        assert_eq!(parse_iso_timestamp("2026-12-20 12:00:00"), Some(utc));
    }

    #[test]
    fn malformed_timestamps_are_rejected() {
        for bad in [
            "",
            "not-a-date",
            "2026-13-01T00:00:00",
            "2026-01-01T25:00:00",
            "2026-01-01T00:00:00+",
        ] {
            assert_eq!(parse_iso_timestamp(bad), None, "{bad}");
        }
    }

    #[test]
    fn now_iso_parses_and_is_recent() {
        let now = now_iso();
        let parsed = parse_iso_timestamp(&now).unwrap();
        let system = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        assert!((system - parsed).abs() <= 5, "{now}");
        assert!(now.ends_with("+00:00"));
    }
}

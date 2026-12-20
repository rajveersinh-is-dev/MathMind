//! Unpredictable per-run tokens and UTC timestamps.
//!
//! Audit sentinels must be impossible for submitted Lean source to reproduce.
//! Tokens are therefore derived from [`std::collections::hash_map::RandomState`]
//! (seeded from OS randomness by the standard library), a process-wide counter
//! and the current time - never from anything the source can observe.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Return a 32-character lowercase hex token that is unique per call.
#[must_use]
pub fn random_token() -> String {
    let mut out = String::with_capacity(32);
    for salt in 0..2u64 {
        let mut hasher = RandomState::new().build_hasher();
        hasher.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
        hasher.write_u64(salt);
        hasher.write_u64(std::process::id().into());
        if let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) {
            hasher.write_u128(now.as_nanos());
        }
        out.push_str(&format!("{:016x}", hasher.finish()));
    }
    out
}

/// Current UTC time as an ISO-8601 string (`YYYY-MM-DDTHH:MM:SS.ffffffZ`).
#[must_use]
pub fn utc_now_iso() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let secs = now.as_secs();
    let micros = now.subsec_micros();
    let days = i64::try_from(secs / 86_400).unwrap_or(0);
    let rem = secs % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{micros:06}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// Convert days since 1970-01-01 into a (year, month, day) civil date.
///
/// Howard Hinnant's `civil_from_days` algorithm; the proleptic Gregorian
/// calendar is assumed, as in `datetime.now(timezone.utc).isoformat()`.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = u32::try_from(doy - (153 * mp + 2) / 5 + 1).unwrap_or(1);
    let m = u32::try_from(if mp < 10 { mp + 3 } else { mp - 9 }).unwrap_or(1);
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_unique_and_hex() {
        let a = random_token();
        let b = random_token();
        assert_eq!(a.len(), 32);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    #[test]
    fn utc_timestamp_is_iso8601() {
        let ts = utc_now_iso();
        assert_eq!(ts.len(), 27, "unexpected timestamp {ts}");
        assert!(ts.ends_with('Z'));
        assert_eq!(&ts[4..5], "-");
        assert_eq!(&ts[10..11], "T");
        assert_eq!(&ts[19..20], ".");
    }

    #[test]
    fn civil_date_epoch_and_known_day() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        // 2026-12-20 is 20807 days after the epoch.
        assert_eq!(civil_from_days(20_807), (2026, 12, 20));
        // Leap day.
        assert_eq!(civil_from_days(18_321), (2020, 2, 29));
    }
}

// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! UTC civil-time formatting for Delta stats and partition values.

use std::time::{SystemTime, UNIX_EPOCH};

/// Milliseconds since the epoch, now.
pub(crate) fn now_millis() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(d) => i64::try_from(d.as_millis()).unwrap_or(i64::MAX),
        Err(e) => -i64::try_from(e.duration().as_millis()).unwrap_or(i64::MAX),
    }
}

/// (year, month, day) of a day count since 1970-01-01 (proleptic Gregorian;
/// H. Hinnant's civil_from_days).
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let m = i64::from(m);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn split(us: i64, unit: i64) -> (i64, i64, u32, u32, u32) {
    let secs = us.div_euclid(unit);
    let frac = us.rem_euclid(unit);
    let days = secs.div_euclid(86_400);
    let sod = secs.rem_euclid(86_400) as u32;
    (days, frac, sod / 3600, sod / 60 % 60, sod % 60)
}

/// `2026-11-28T10:00:00.123Z` for a millisecond timestamp.
pub(crate) fn iso8601_millis(ms: i64) -> String {
    let (days, frac, h, mi, s) = split(ms, 1000);
    let (y, m, d) = civil(days);
    format!("{y:04}-{m:02}-{d:02}T{h:02}:{mi:02}:{s:02}.{frac:03}Z")
}

/// The Delta partition-value form of a microsecond timestamp:
/// `2026-11-28 10:00:00.123456`.
pub(crate) fn partition_timestamp(us: i64) -> String {
    let (days, frac, h, mi, s) = split(us, 1_000_000);
    let (y, m, d) = civil(days);
    format!("{y:04}-{m:02}-{d:02} {h:02}:{mi:02}:{s:02}.{frac:06}")
}

/// Parses `YYYY-MM-DD HH:MM:SS[.ffffff]` (also with `T` and a trailing `Z`).
pub(crate) fn parse_partition_timestamp(s: &str) -> Option<i64> {
    let s = s.strip_suffix('Z').unwrap_or(s);
    let (date, clock) = s.split_once([' ', 'T'])?;
    let mut dp = date.splitn(3, '-');
    let y: i64 = dp.next()?.parse().ok()?;
    let m: u32 = dp.next()?.parse().ok()?;
    let d: u32 = dp.next()?.parse().ok()?;
    let (hms, frac) = clock.split_once('.').unwrap_or((clock, ""));
    let mut tp = hms.splitn(3, ':');
    let h: i64 = tp.next()?.parse().ok()?;
    let mi: i64 = tp.next()?.parse().ok()?;
    let sec: i64 = tp.next()?.parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || h > 23 || mi > 59 || sec > 60 {
        return None;
    }
    if frac.len() > 6 || !frac.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut us: i64 = if frac.is_empty() {
        0
    } else {
        frac.parse().ok()?
    };
    for _ in frac.len()..6 {
        us *= 10;
    }
    let days = days_from_civil(y, m, d);
    Some(((days * 86_400 + h * 3600 + mi * 60 + sec) * 1_000_000) + us)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_instants() {
        assert_eq!(iso8601_millis(0), "1970-01-01T00:00:00.000Z");
        // 2026-11-28T10:00:00Z = 1_795_860_000 s.
        assert_eq!(
            iso8601_millis(1_795_860_000_123),
            "2026-11-28T10:00:00.123Z"
        );
        assert_eq!(iso8601_millis(-1), "1969-12-31T23:59:59.999Z");
        assert_eq!(iso8601_millis(951_782_400_000), "2000-02-29T00:00:00.000Z");
        assert_eq!(
            partition_timestamp(1_795_860_000_000_001),
            "2026-11-28 10:00:00.000001"
        );
    }

    #[test]
    fn partition_round_trip() {
        for us in [
            0i64,
            1,
            -1,
            1_795_860_000_123_456,
            -86_400_000_001,
            253_402_300_799_999_999,
        ] {
            assert_eq!(
                parse_partition_timestamp(&partition_timestamp(us)),
                Some(us),
                "{us}"
            );
        }
        assert_eq!(
            parse_partition_timestamp("2026-11-28 10:00:00"),
            Some(1_795_860_000_000_000)
        );
        assert_eq!(
            parse_partition_timestamp("2026-11-28T10:00:00.5Z"),
            Some(1_795_860_000_500_000)
        );
        assert!(parse_partition_timestamp("2026-13-01 00:00:00").is_none());
        assert!(parse_partition_timestamp("nonsense").is_none());
    }
}

//! UTC timestamps without an extra date/time dependency.

use std::time::{SystemTime, UNIX_EPOCH};

/// Milliseconds since the Unix epoch.
pub fn now_unix_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0)
}

/// Current time as RFC 3339 with millisecond precision and a `Z` suffix.
pub fn now_rfc3339() -> String {
    rfc3339_from_unix_ms(now_unix_ms() as u64)
}

/// RFC 3339 timestamp `seconds` from now.
pub fn rfc3339_after_secs(seconds: u64) -> String {
    rfc3339_from_unix_ms((now_unix_ms() as u64).saturating_add(seconds.saturating_mul(1_000)))
}

/// RFC 3339 timestamp `seconds` before now.
pub fn rfc3339_before_secs(seconds: u64) -> String {
    rfc3339_from_unix_ms((now_unix_ms() as u64).saturating_sub(seconds.saturating_mul(1_000)))
}

/// Format a Unix millisecond timestamp as RFC 3339 UTC.
pub fn rfc3339_from_unix_ms(unix_ms: u64) -> String {
    let seconds = (unix_ms / 1_000) as i64;
    let millis = unix_ms % 1_000;
    let days = seconds.div_euclid(86_400);
    let seconds_of_day = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = seconds_of_day / 3_600;
    let minute = (seconds_of_day % 3_600) / 60;
    let second = seconds_of_day % 60;

    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

/// RFC 3339 timestamp `seconds` after `base`, which must be in fixed UTC form
/// `YYYY-MM-DDTHH:MM:SS.mmmZ`.
pub fn rfc3339_add_secs(base: &str, seconds: u64) -> Option<String> {
    let unix_ms = parse_rfc3339_unix_ms(base)?;
    let updated = unix_ms.checked_add(seconds.checked_mul(1_000)?)?;
    Some(rfc3339_from_unix_ms(updated))
}

/// Parse fixed-width UTC `YYYY-MM-DDTHH:MM:SS.mmmZ` into Unix milliseconds.
pub fn parse_rfc3339_unix_ms(value: &str) -> Option<u64> {
    let bytes = value.as_bytes();
    if bytes.len() != 24
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes[10] != b'T'
        || bytes[13] != b':'
        || bytes[16] != b':'
        || bytes[19] != b'.'
        || bytes[23] != b'Z'
    {
        return None;
    }

    let year = value[0..4].parse::<i64>().ok()?;
    let month = value[5..7].parse::<u32>().ok()?;
    let day = value[8..10].parse::<u32>().ok()?;
    let hour = value[11..13].parse::<u64>().ok()?;
    let minute = value[14..16].parse::<u64>().ok()?;
    let second = value[17..19].parse::<u64>().ok()?;
    let millis = value[20..23].parse::<u64>().ok()?;

    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }

    let days = days_from_civil(year, month, day);
    if days < 0 || civil_from_days(days) != (year, month, day) {
        return None;
    }

    let secs = (days as u64)
        .checked_mul(86_400)?
        .checked_add(hour * 3_600 + minute * 60 + second)?;
    secs.checked_mul(1_000)?.checked_add(millis)
}

/// Howard Hinnant's `days_from_civil` algorithm.
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month_prime = if month > 2 { month - 3 } else { month + 9 } as i64;
    let day_of_year = (153 * month_prime + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// Howard Hinnant's `civil_from_days` algorithm.
fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
    let z = days_since_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let mut year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * month_prime + 2) / 5 + 1) as u32;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    } as u32;
    if month <= 2 {
        year += 1;
    }
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::{civil_from_days, rfc3339_from_unix_ms};

    #[test]
    fn formats_epoch_and_known_dates() {
        assert_eq!(rfc3339_from_unix_ms(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(
            rfc3339_from_unix_ms(1_704_067_200_000),
            "2024-01-01T00:00:00.000Z"
        );
        assert_eq!(
            rfc3339_from_unix_ms(1_704_067_199_000),
            "2023-12-31T23:59:59.000Z"
        );
        assert_eq!(
            rfc3339_from_unix_ms(1_767_225_600_123),
            "2026-01-01T00:00:00.123Z"
        );
        assert_eq!(
            rfc3339_from_unix_ms(1_796_083_200_000),
            "2026-12-01T00:00:00.000Z"
        );
        assert_eq!(
            rfc3339_from_unix_ms(1_796_083_199_999),
            "2026-11-30T23:59:59.999Z"
        );
    }

    #[test]
    fn civil_days_round_trip_known_leap_day() {
        assert_eq!(civil_from_days(19_782), (2024, 2, 29));
    }

    #[test]
    fn parses_and_adds_seconds_to_rfc3339() {
        assert_eq!(
            super::parse_rfc3339_unix_ms("1970-01-01T00:00:00.000Z"),
            Some(0)
        );
        assert_eq!(
            super::rfc3339_add_secs("2026-12-31T23:58:00.500Z", 300),
            Some("2027-01-01T00:03:00.500Z".to_owned())
        );
        assert_eq!(
            super::parse_rfc3339_unix_ms("2026-02-30T00:00:00.000Z"),
            None
        );
    }
}

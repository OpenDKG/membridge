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
    rfc3339_from_unix_ms(now_unix_ms() as u64 + seconds * 1_000)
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
}

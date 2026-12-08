//! Pure-Rust UTC ISO-8601 timestamp formatting for OOXML revision and comment metadata.

use std::time::{SystemTime, UNIX_EPOCH};

const SECS_PER_DAY: i128 = 86_400;

/// Formats a Unix epoch timestamp in seconds as an ISO-8601 UTC string (`YYYY-MM-DDTHH:MM:SSZ`).
#[must_use]
pub fn format_utc_iso8601(epoch_secs: i64) -> String {
    let total_secs = i128::from(epoch_secs);
    let days = total_secs.div_euclid(SECS_PER_DAY);
    let sec_of_day = total_secs.rem_euclid(SECS_PER_DAY);

    let hour = sec_of_day / 3_600;
    let minute = (sec_of_day % 3_600) / 60;
    let second = sec_of_day % 60;

    // Howard Hinnant civil-from-days algorithm in proleptic Gregorian calendar.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i128::from(month <= 2);

    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// Returns the current system clock formatted as an ISO-8601 UTC string (`YYYY-MM-DDTHH:MM:SSZ`).
#[must_use]
pub fn current_utc_iso8601() -> String {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(d) => format_utc_iso8601(i64::try_from(d.as_secs()).unwrap_or(i64::MAX)),
        Err(e) => {
            let secs = i64::try_from(e.duration().as_secs()).unwrap_or(i64::MAX);
            format_utc_iso8601(secs.saturating_neg())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{current_utc_iso8601, format_utc_iso8601};

    #[test]
    fn utc_iso8601_formats_epoch_leap_year_and_modern_timestamps() {
        assert_eq!(format_utc_iso8601(0), "1970-01-01T00:00:00Z");
        assert_eq!(format_utc_iso8601(-1), "1969-12-31T23:59:59Z");
        assert_eq!(format_utc_iso8601(-86_400), "1969-12-31T00:00:00Z");
        assert_eq!(format_utc_iso8601(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(format_utc_iso8601(-2_203_891_200), "1900-03-01T00:00:00Z");
        assert_eq!(format_utc_iso8601(1_709_210_096), "2024-02-29T12:34:56Z");
        assert_eq!(format_utc_iso8601(1_795_341_300), "2026-11-22T09:55:00Z");

        let _ = format_utc_iso8601(i64::MIN);
        let _ = format_utc_iso8601(i64::MAX);

        let now = current_utc_iso8601();
        assert_eq!(now.len(), 20);
        assert_eq!(&now[10..11], "T");
        assert!(now.ends_with('Z'));
    }
}

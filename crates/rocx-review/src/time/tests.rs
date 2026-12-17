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

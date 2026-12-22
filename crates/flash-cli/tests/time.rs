#![forbid(unsafe_code)]

use flash_cli::time::{format_age_ms, format_utc_ms, parse_time_ms};

#[test]
fn parses_unix_seconds_and_milliseconds() {
    assert_eq!(parse_time_ms("0").expect("zero"), 0);
    assert_eq!(
        parse_time_ms("1700000000").expect("seconds"),
        1_700_000_000_000
    );
    assert_eq!(
        parse_time_ms("1700000000000").expect("milliseconds"),
        1_700_000_000_000
    );
}

#[test]
fn parses_utc_dates_and_times() {
    assert_eq!(parse_time_ms("1970-01-01T00:00:00Z").expect("epoch"), 0);
    assert_eq!(
        parse_time_ms("2026-12-17T07:44:40Z").expect("date time"),
        1_797_493_480_000
    );
    assert_eq!(
        parse_time_ms("2024-11-14 22:13:20").expect("space separator"),
        1_731_622_400_000
    );
    assert_eq!(
        parse_time_ms("2026-12-17").expect("date only"),
        1_797_465_600_000
    );
}

#[test]
fn rejects_invalid_times() {
    for value in [
        "",
        "yesterday",
        "2026-13-01",
        "2026-02-30",
        "2026-01-01T25:00:00Z",
    ] {
        assert!(parse_time_ms(value).is_err(), "{value:?}");
    }
}

#[test]
fn formats_utc_in_the_text_form_that_at_accepts() {
    assert_eq!(format_utc_ms(0), "1970-01-01T00:00:00Z");
    assert_eq!(format_utc_ms(1_797_493_480_000), "2026-12-17T07:44:40Z");
    assert_eq!(format_utc_ms(1_731_622_400_000), "2024-11-14T22:13:20Z");
    // Milliseconds are truncated, never rounded up into the next second.
    assert_eq!(format_utc_ms(1_797_493_480_999), "2026-12-17T07:44:40Z");
}

#[test]
fn format_utc_handles_leap_days_and_century_rules() {
    for text in [
        "2024-02-29T23:59:59Z",
        "2000-02-29T00:00:00Z",
        "2100-03-01T00:00:00Z",
        "2026-12-31T23:59:59Z",
    ] {
        let ms = parse_time_ms(text).expect("parse");
        assert_eq!(format_utc_ms(ms), text);
    }
}

#[test]
fn format_utc_round_trips_through_the_parser() {
    // Roughly every 37th day for 110 years, at an odd time of day.
    for day in (0..40_000_u64).step_by(37) {
        let ms = day * 86_400_000 + 12_345_000;
        let text = format_utc_ms(ms);
        assert_eq!(parse_time_ms(&text).expect("parse back"), ms, "{text}");
    }
}

#[test]
fn formats_ages_with_one_coarse_unit() {
    assert_eq!(format_age_ms(0), "0s");
    assert_eq!(format_age_ms(999), "0s");
    assert_eq!(format_age_ms(12_000), "12s");
    assert_eq!(format_age_ms(59_999), "59s");
    assert_eq!(format_age_ms(60_000), "1m");
    assert_eq!(format_age_ms(3_599_999), "59m");
    assert_eq!(format_age_ms(3_600_000), "1h");
    assert_eq!(format_age_ms(86_399_999), "23h");
    assert_eq!(format_age_ms(86_400_000), "1d");
    assert_eq!(format_age_ms(u64::MAX), "213503982334d");
}

#[test]
fn log_ages_use_two_units_so_old_copies_stay_apart() {
    for (seconds, expected) in [
        (0, "0s ago"),
        (59, "59s ago"),
        (60, "1m ago"),
        (3599, "59m ago"),
        (3600, "1h ago"),
        (9600, "2h 40m ago"),
        (86_399, "23h 59m ago"),
        (86_400, "1d ago"),
        (194_400, "2d 6h ago"),
    ] {
        assert_eq!(flash_cli::time::format_ago_ms(seconds * 1000), expected);
    }
}

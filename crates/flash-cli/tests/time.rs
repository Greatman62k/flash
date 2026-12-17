#![forbid(unsafe_code)]

use flash_cli::time::parse_time_ms;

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

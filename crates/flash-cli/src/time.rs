//! Parse `--at` timestamps and format times for people, without adding a date library.

use anyhow::{Context, Result, bail};

const MILLISECOND_THRESHOLD: u64 = 100_000_000_000;

/// Parse Unix seconds, Unix milliseconds, or a UTC date/time.
///
/// Numeric values below 100 billion are treated as seconds; larger values are
/// milliseconds. UTC text accepts `YYYY-MM-DD` and `YYYY-MM-DDTHH:MM[:SS]Z`.
pub fn parse_time_ms(input: &str) -> Result<u64> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        bail!("time is empty; use Unix seconds, Unix milliseconds, or YYYY-MM-DDTHH:MM:SSZ");
    }
    if trimmed.bytes().all(|byte| byte.is_ascii_digit()) {
        let value = trimmed
            .parse::<u64>()
            .with_context(|| format!("parse time {trimmed:?}"))?;
        return Ok(if value >= MILLISECOND_THRESHOLD {
            value
        } else {
            value.saturating_mul(1000)
        });
    }
    parse_utc(trimmed)
}

/// Parse an `--at` value as the last millisecond it names.
///
/// Times are shown to the second, so a time typed to the second (or less) takes
/// in that whole second. A value given in milliseconds is exact.
pub fn parse_at_ms(input: &str) -> Result<u64> {
    let time_ms = parse_time_ms(input)?;
    let trimmed = input.trim();
    let in_milliseconds = trimmed
        .parse::<u64>()
        .is_ok_and(|value| value >= MILLISECOND_THRESHOLD);
    let has_fraction = trimmed.contains('.');
    Ok(if in_milliseconds || has_fraction {
        time_ms
    } else {
        time_ms.saturating_add(999)
    })
}

/// Format Unix milliseconds as `YYYY-MM-DDTHH:MM:SSZ` (UTC, milliseconds truncated).
///
/// The text is accepted by [`parse_time_ms`], so it can be pasted into `--at`.
pub fn format_utc_ms(ms: u64) -> String {
    let seconds = ms / 1000;
    let days = i64::try_from(seconds / 86_400).unwrap_or(0);
    let (year, month, day) = civil_from_days(days);
    let in_day = seconds % 86_400;
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        in_day / 3600,
        in_day % 3600 / 60,
        in_day % 60
    )
}

/// Format a duration in milliseconds with one coarse unit: `12s`, `5m`, `3h` or `2d`.
pub fn format_age_ms(ms: u64) -> String {
    let seconds = ms / 1000;
    match seconds {
        0..=59 => format!("{seconds}s"),
        60..=3599 => format!("{}m", seconds / 60),
        3600..=86_399 => format!("{}h", seconds / 3600),
        _ => format!("{}d", seconds / 86_400),
    }
}

/// Format an age for `flash log`: `30s ago`, `5m ago`, `2h 40m ago`, `2d 6h ago`.
pub fn format_ago_ms(ms: u64) -> String {
    let seconds = ms / 1000;
    let (major, minor) = match seconds {
        0..=3599 => return format!("{} ago", format_age_ms(ms)),
        3600..=86_399 => ((seconds / 3600, 'h'), (seconds % 3600 / 60, 'm')),
        _ => ((seconds / 86_400, 'd'), (seconds % 86_400 / 3600, 'h')),
    };
    let rest = match minor {
        (0, _) => String::new(),
        (value, unit) => format!(" {value}{unit}"),
    };
    format!("{}{}{rest} ago", major.0, major.1)
}

fn parse_utc(input: &str) -> Result<u64> {
    let (date, time) = match input.split_once('T').or_else(|| input.split_once(' ')) {
        Some((date, time)) => (date, Some(time)),
        None => (input, None),
    };
    let mut date_parts = date.split('-');
    let year = parse_part(date_parts.next(), "year")?;
    let month = parse_part(date_parts.next(), "month")?;
    let day = parse_part(date_parts.next(), "day")?;
    if date_parts.next().is_some() {
        bail!("invalid date {date:?}; use YYYY-MM-DD");
    }
    let (hour, minute, second) = match time {
        Some(time) => parse_clock(time)?,
        None => (0, 0, 0),
    };
    validate_date(year, month, day)?;
    if hour > 23 || minute > 59 || second > 59 {
        bail!("invalid UTC time {input:?}");
    }
    let days = days_from_civil(i64::from(year), month, day);
    if days < 0 {
        bail!("time {input:?} is before the Unix epoch");
    }
    let seconds = days
        .checked_mul(86_400)
        .and_then(|value| {
            value.checked_add(i64::from(hour) * 3600 + i64::from(minute) * 60 + i64::from(second))
        })
        .context("time overflows")?;
    u64::try_from(seconds)
        .ok()
        .and_then(|value| value.checked_mul(1000))
        .context("time overflows milliseconds")
}

fn parse_clock(time: &str) -> Result<(u32, u32, u32)> {
    let time = time.trim_end_matches(['Z', 'z']);
    let mut parts = time.split(':');
    let hour = parse_part(parts.next(), "hour")?;
    let minute = parse_part(parts.next(), "minute")?;
    let second = match parts.next() {
        Some(value) => {
            let whole = value.split('.').next().unwrap_or(value);
            parse_part(Some(whole), "second")?
        }
        None => 0,
    };
    if parts.next().is_some() {
        bail!("invalid UTC time {time:?}");
    }
    Ok((hour, minute, second))
}

fn parse_part(value: Option<&str>, what: &'static str) -> Result<u32> {
    let Some(value) = value else {
        bail!("missing {what} in time");
    };
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        bail!("invalid {what} in time");
    }
    value
        .parse::<u32>()
        .with_context(|| format!("invalid {what} in time"))
}

fn validate_date(year: u32, month: u32, day: u32) -> Result<()> {
    if !(1..=12).contains(&month) {
        bail!("invalid month {month}; expected 1-12");
    }
    let max_day = days_in_month(year, month);
    if day == 0 || day > max_day {
        bail!("invalid day {day} for {year:04}-{month:02}");
    }
    Ok(())
}

fn days_in_month(year: u32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

fn is_leap_year(year: u32) -> bool {
    year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400))
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month_prime = (i64::from(month) + 9) % 12;
    let day_of_year = (153 * month_prime + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// Inverse of [`days_from_civil`]: days since 1970-01-01 to (year, month, day).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let shifted = days + 719_468;
    let era = if shifted >= 0 {
        shifted
    } else {
        shifted - 146_096
    } / 146_097;
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = u32::try_from(day_of_year - (153 * month_prime + 2) / 5 + 1).unwrap_or(1);
    let month = u32::try_from(if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    })
    .unwrap_or(1);
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

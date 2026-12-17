//! Parse `--at` timestamps without adding a date library.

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

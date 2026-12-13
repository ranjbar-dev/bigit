//! Human durations as GitLab accepts them (`timeout`, `start_in`, `artifacts:expire_in`).
//!
//! GitLab uses the `chronic_duration` gem. This is a compatible subset: a sequence of
//! `<number> <unit>` pairs separated by spaces, commas or `and` (`1h 30m`, `2 hrs 20 min`,
//! `1 week and 2 days`, `90 minutes`, `1.5h`), a bare number of seconds (`3600`) and colon
//! clock forms (`1:30:00`, `45:00`). A month is 30 days and a year 365 days, like the gem.

use thiserror::Error;

/// A duration that could not be parsed.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[error("`{0}` is not a valid duration")]
pub struct DurationError(pub String);

const MINUTE: f64 = 60.0;
const HOUR: f64 = 3600.0;
const DAY: f64 = 86_400.0;
const WEEK: f64 = 7.0 * DAY;
const MONTH: f64 = 30.0 * DAY;
const YEAR: f64 = 365.0 * DAY;

fn unit_seconds(unit: &str) -> Option<f64> {
    Some(match unit {
        "s" | "sec" | "secs" | "second" | "seconds" => 1.0,
        "m" | "min" | "mins" | "minute" | "minutes" => MINUTE,
        "h" | "hr" | "hrs" | "hour" | "hours" => HOUR,
        "d" | "day" | "days" => DAY,
        "w" | "wk" | "wks" | "week" | "weeks" => WEEK,
        "mo" | "mos" | "month" | "months" => MONTH,
        "y" | "yr" | "yrs" | "year" | "years" => YEAR,
        _ => return None,
    })
}

/// Parses a duration into whole seconds (rounded down).
pub fn parse_duration(input: &str) -> Result<u64, DurationError> {
    let err = || DurationError(input.to_owned());
    let s = input.trim().to_ascii_lowercase();
    if s.is_empty() || s.len() > 200 {
        return Err(err());
    }
    if s.contains(':') {
        return parse_clock(&s).ok_or_else(err);
    }
    let bytes = s.as_bytes();
    let mut i = 0;
    let mut total = 0f64;
    let mut pairs = 0;
    while i < bytes.len() {
        // separators
        if bytes[i] == b' ' || bytes[i] == b',' || bytes[i] == b'\t' {
            i += 1;
            continue;
        }
        if s[i..].starts_with("and") && pairs > 0 {
            let after = bytes.get(i + 3).copied();
            if after.is_none() || after == Some(b' ') {
                i += 3;
                continue;
            }
        }
        // number
        let start = i;
        while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
            i += 1;
        }
        if start == i {
            return Err(err());
        }
        let number: f64 = s[start..i].parse().map_err(|_| err())?;
        while i < bytes.len() && bytes[i] == b' ' {
            i += 1;
        }
        let ustart = i;
        while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
            i += 1;
        }
        let unit = &s[ustart..i];
        let mult = if unit.is_empty() {
            1.0
        } else {
            unit_seconds(unit).ok_or_else(err)?
        };
        total += number * mult;
        pairs += 1;
    }
    if pairs == 0 || !total.is_finite() || total < 0.0 || total > 1e15 {
        return Err(err());
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Ok(total as u64)
}

fn parse_clock(s: &str) -> Option<u64> {
    let parts: Vec<&str> = s.split(':').collect();
    if parts.len() < 2 || parts.len() > 3 {
        return None;
    }
    let mut total: u64 = 0;
    for p in &parts {
        if p.is_empty() || p.len() > 9 || !p.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        total = total.checked_mul(60)?.checked_add(p.parse::<u64>().ok()?)?;
    }
    Some(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table() {
        let cases: &[(&str, u64)] = &[
            ("3600", 3600),
            ("1h", 3600),
            ("1h 30m", 5400),
            ("1h30m", 5400),
            ("90 minutes", 5400),
            ("2 hrs 20 min", 8400),
            ("3 mins 4 sec", 184),
            ("1 week", 604_800),
            ("1 week and 2 days", 777_600),
            ("2 weeks, 1 day", 1_296_000),
            ("1 month", 2_592_000),
            ("1 year", 31_536_000),
            ("1.5h", 5400),
            ("1:30:00", 5400),
            ("45:00", 2700),
            ("  10 Minutes ", 600),
            ("30 days", 2_592_000),
        ];
        for (input, want) in cases {
            assert_eq!(parse_duration(input), Ok(*want), "{input}");
        }
    }

    #[test]
    fn rejects() {
        for bad in [
            "",
            "never",
            "abc",
            "1 fortnight",
            "h",
            "1:2:3:4",
            "1::2",
            "--1h",
            "and 1h",
        ] {
            assert!(parse_duration(bad).is_err(), "{bad}");
        }
    }
}

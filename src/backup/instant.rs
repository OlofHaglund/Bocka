//! RFC 3339 instants of the backup file (`design/backup-format.md`, rule 5): strict
//! parsing and writing in UTC. No time library: the file format is
//! small and fixed.

use crate::{
    clock::{DAY, SECOND},
    tasks::{
        recurrence::add_days,
        validation::{CalDate, days_in_month},
    },
};

/// Earliest accepted year; the app's data starts in 2000, older instants are values
/// the app could never have written.
const YEAR_MIN: i64 = 1970;
/// Latest accepted year.
const YEAR_MAX: i64 = 2200;

/// Parses `YYYY-MM-DDTHH:MM:SS[.f{1,9}](Z|+HH:MM|-HH:MM)` into Unix seconds (UTC).
/// A space or lower-case `t`/`z` instead of `T`/`Z`, a missing zone, a second 60,
/// an impossible calendar day, a year outside 1970 to 2200 or a time before 1970 in UTC
/// (the export would write a year that is refused here) is `None`.
pub fn parse(text: &str) -> Option<i64> {
    parts(text).map(|(seconds, _)| seconds)
}

/// [`parse`] into the time of [`crate::clock`], rounded to microseconds.
pub fn parse_exact(text: &str) -> Option<i64> {
    parts(text).map(|(seconds, nanos)| seconds * SECOND + (nanos + 500) / 1000)
}

/// The Unix seconds and the nanoseconds of an instant ([`parse`]).
fn parts(text: &str) -> Option<(i64, i64)> {
    let b = text.as_bytes();
    if b.len() < 20 || !text.is_ascii() {
        return None;
    }
    let digits = |from: usize, to: usize| -> Option<i64> {
        b.get(from..to)?.iter().all(u8::is_ascii_digit).then(|| {
            b[from..to]
                .iter()
                .fold(0, |n, c| n * 10 + i64::from(c - b'0'))
        })
    };
    if b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let (year, month, day) = (digits(0, 4)?, digits(5, 7)?, digits(8, 10)?);
    let (hour, minute, second) = (digits(11, 13)?, digits(14, 16)?, digits(17, 19)?);
    let mut at = 19;
    let mut nanos = 0;
    if b[at] == b'.' {
        let start = at + 1;
        at = start;
        while b.get(at).is_some_and(u8::is_ascii_digit) {
            at += 1;
        }
        if !(1..=9).contains(&(at - start)) {
            return None;
        }
        nanos = digits(start, at)? * 10i64.pow(9 - (at - start) as u32);
    }
    let offset = match &b[at..] {
        [b'Z'] => 0,
        [sign @ (b'+' | b'-'), ..] if b.len() == at + 6 && b[at + 3] == b':' => {
            let (h, m) = (digits(at + 1, at + 3)?, digits(at + 4, at + 6)?);
            if h > 23 || m > 59 {
                return None;
            }
            let seconds = h * 3600 + m * 60;
            if *sign == b'+' { seconds } else { -seconds }
        }
        _ => return None,
    };
    if !(YEAR_MIN..=YEAR_MAX).contains(&year)
        || !(1..=12).contains(&month)
        || day < 1
        || day > i64::from(days_in_month(year as i32, month as u32))
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    let days = days_from_civil(year, month, day);
    let seconds = days * 86_400 + hour * 3600 + minute * 60 + second - offset;
    (seconds >= 0).then_some((seconds, nanos))
}

/// Days since 1970-01-01 of a proleptic Gregorian date (Howard Hinnant's algorithm).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Turns the text of a UTC timestamp as Postgres writes it as JSON
/// (`2026-11-14T18:00:00.25`, no zone, no trailing zeros) into an RFC 3339 instant by
/// adding `Z`.
pub fn with_zone(text: &str) -> String {
    format!("{text}Z")
}

/// The time `at` ([`crate::clock`]) as an RFC 3339 instant in UTC, without trailing zeros
/// (`2026-11-14T18:00:00.25Z`).
pub fn text(at: i64) -> String {
    const EPOCH: CalDate = CalDate {
        year: 1970,
        month: 1,
        day: 1,
    };
    let day = add_days(EPOCH, at.div_euclid(DAY)).unwrap_or(EPOCH);
    let (seconds, micros) = (at.rem_euclid(DAY) / SECOND, at.rem_euclid(SECOND));
    let (hour, minute, second) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    let fraction = match micros {
        0 => String::new(),
        micros => format!(".{micros:06}").trim_end_matches('0').to_owned(),
    };
    format!("{day}T{hour:02}:{minute:02}:{second:02}{fraction}Z")
}

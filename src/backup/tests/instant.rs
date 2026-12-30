//! Instants to the microsecond (APP010). The expected values are those of Postgres, which made
//! the backup files of the first versions.

use crate::{
    backup::instant::{parse, parse_exact, text},
    clock::{DAY, SECOND},
};

/// `count` numbers below `limit` that look random and are always the same.
fn numbers(count: usize, limit: i64) -> Vec<i64> {
    let mut state = 1u64;
    let next = || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        ((state >> 11) as i64) % limit
    };
    std::iter::repeat_with(next).take(count).collect()
}

/// Midnights, years and seconds where something carries over, and random times until 2200.
fn times() -> Vec<i64> {
    let mut times = vec![0, 1, SECOND - 1, SECOND, DAY - 1, DAY, 951_782_400 * SECOND];
    times.extend(numbers(2000, 230 * 365 * DAY));
    // Ends with zeros, which are left out.
    times.extend(
        numbers(300, 230 * 365 * DAY / 1000)
            .iter()
            .map(|at| at * 1000),
    );
    times
}

/// What is written is read as the same time.
#[test]
fn written_instants_are_read_again() {
    for at in times() {
        assert_eq!(parse_exact(&text(at)), Some(at), "{at}");
    }
}

/// Instants as Postgres writes them, also before 1970: zeros at the end are left out.
#[test]
fn written_instants_are_those_of_postgres() {
    for (at, expected) in [
        (0, "1970-01-01T00:00:00Z"),
        (1, "1970-01-01T00:00:00.000001Z"),
        (10, "1970-01-01T00:00:00.00001Z"),
        (999999, "1970-01-01T00:00:00.999999Z"),
        (1000000, "1970-01-01T00:00:01Z"),
        (86399999999, "1970-01-01T23:59:59.999999Z"),
        (86400000000, "1970-01-02T00:00:00Z"),
        (951782400000000, "2000-02-29T00:00:00Z"),
        (951868799999999, "2000-02-29T23:59:59.999999Z"),
        (1583020800500000, "2020-03-01T00:00:00.5Z"),
        (1798761599123450, "2026-12-31T23:59:59.12345Z"),
        (4107542400000000, "2100-03-01T00:00:00Z"),
        (4133980799999000, "2100-12-31T23:59:59.999Z"),
        (-1, "1969-12-31T23:59:59.999999Z"),
        (-1000000, "1969-12-31T23:59:59Z"),
        (-86400000000, "1969-12-31T00:00:00Z"),
        (-86400000001, "1969-12-30T23:59:59.999999Z"),
        (-2208988800000000, "1900-01-01T00:00:00Z"),
        (-12219292800000000, "1582-10-15T00:00:00Z"),
    ] {
        assert_eq!(text(at), expected, "{at}");
    }
}

/// Every number of decimals and any distance from UTC is read as by Postgres, rounded to
/// microseconds.
#[test]
fn read_instants_are_those_of_postgres() {
    for (text, expected) in [
        ("2026-11-14T18:00:00Z", 1794679200000000),
        ("2026-11-14T18:00:00.1Z", 1794679200100000),
        ("2026-11-14T18:00:00.12+01:00", 1794675600120000),
        ("2026-11-14T18:00:00.123-01:00", 1794682800123000),
        ("2026-11-14T18:00:00.1234+05:45", 1794658500123400),
        ("2026-11-14T18:00:00.12345-03:30", 1794691800123450),
        ("2026-11-14T18:00:00.123456+14:00", 1794628800123456),
        ("2026-11-14T18:00:00.1234564-12:00", 1794722400123456),
        ("2026-11-14T18:00:00.1234567Z", 1794679200123457),
        ("2026-11-14T18:00:00.12345678Z", 1794679200123457),
        ("2026-11-14T18:00:00.123456789Z", 1794679200123457),
        ("2026-11-14T00:30:00+01:00", 1794612600000000),
        ("2026-12-31T23:30:00-01:00", 1798763400000000),
        ("2028-02-29T23:59:59.999999501Z", 1835481600000000),
        ("2028-03-01T00:30:00+00:45", 1835480700000000),
        ("2100-02-28T23:30:00-00:45", 4107543300000000),
        ("2026-12-31T23:59:59.999999501Z", 1798761600000000),
        ("1970-01-01T00:00:00Z", 0),
    ] {
        assert_eq!(parse_exact(text), Some(expected), "{text}");
    }
}

/// Rounding goes up from a half, into the next second and year if need be; [`parse`] cuts off.
#[test]
fn decimals_are_rounded_to_microseconds() {
    let second = 1_798_761_599; // 2026-12-31T23:59:59Z
    for (decimals, micros) in [
        ("", 0),
        (".1", 100_000),
        (".000001", 1),
        (".0000004", 0),
        (".0000005", 1),
        (".000000499", 0),
        (".123456789", 123_457),
        (".999999499", 999_999),
        (".9999995", SECOND),
        (".999999999", SECOND),
    ] {
        let written = format!("2026-12-31T23:59:59{decimals}Z");
        let expected = second * SECOND + micros;
        assert_eq!(parse_exact(&written), Some(expected), "{written}");
        assert_eq!(parse(&written), Some(second), "{written}");
    }
    assert_eq!(text((second + 1) * SECOND), "2027-01-01T00:00:00Z");
    assert_eq!(text(-1), "1969-12-31T23:59:59.999999Z");
    // An offset can't lead to a time before 1970, which would be written as a refused year.
    assert_eq!(parse_exact("1970-01-01T00:59:59.5+01:00"), None);
    assert_eq!(parse_exact("1970-01-01T01:00:00+01:00"), Some(0));
}

/// Both readings refuse the same texts.
#[test]
fn what_is_no_instant_is_refused_by_both() {
    for wrong in [
        "",
        "2026-11-14",
        "2026-11-14T18:00:00",
        "2026-11-14 18:00:00Z",
        "2026-11-14T18:00:00.Z",
        "2026-11-14T18:00:00.1234567890Z",
        "2026-02-29T18:00:00Z",
        "2026-11-14T24:00:00Z",
        "2026-11-14T18:00:60Z",
        "1969-12-31T23:59:59Z",
        "2201-01-01T00:00:00Z",
    ] {
        assert_eq!((parse(wrong), parse_exact(wrong)), (None, None), "{wrong}");
    }
}

/// Known differences: Postgres would round an exact half to the even neighbour, and refuse a
/// distance from UTC of 16 hours or more, which no place on earth has.
#[test]
fn known_differences_from_postgres() {
    let half = "1970-01-01T00:00:01.0000005Z";
    assert_eq!(parse_exact(half), Some(SECOND + 1));
    let far = "1970-01-02T00:00:00+16:00";
    assert_eq!(parse_exact(far), Some(8 * 3600 * SECOND));
}

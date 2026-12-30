//! Time zones: the days and moments in the copy of the zone data in the program, and only exact
//! names count.

use jiff::{Timestamp, tz::TimeZoneDatabase};

use super::super::{
    super::{
        recurrence::add_days,
        validation::{RemindAt, parse_date},
    },
    Calendar,
    zone::Zone,
};
use crate::clock::SECOND;

/// In every zone a day begins at the moment of its midnight, and the hours before belong to the
/// day before. From 2012 on, after the last zone that left out a whole day.
#[test]
fn days_begin_at_midnight_in_every_zone() {
    let midnight = RemindAt { hour: 0, minute: 0 };
    let mut count = 0;
    for name in TimeZoneDatabase::bundled().available() {
        let Some(zone) = Zone::named(name.as_str()) else {
            continue;
        };
        count += 1;
        let mut day = parse_date("2012-01-10").unwrap().unwrap();
        while day.year < 2038 {
            let at = zone.moment(day, midnight);
            assert_eq!(zone.day(at), day, "{name}");
            // Some zones went back over midnight, by at most three hours.
            let before = zone.day(at - 4 * 3600 * SECOND);
            assert_eq!(add_days(before, 1), Some(day), "{name}");
            day = add_days(day, 61).unwrap();
        }
    }
    assert!(count > 500, "{count}");
}

/// The moment of a day and time in UTC, as Postgres gives it: on ordinary days, when the clocks
/// skip the time or it comes twice, also by half an hour, at the ends of the accepted dates,
/// and long after the last change that the data lists.
#[test]
fn moments_are_those_of_postgres() {
    for (zone, local, expected) in [
        ("Europe/Dublin", "2026-03-29 00:55", "2026-03-29 00:55"),
        ("Europe/Dublin", "2026-03-29 01:30", "2026-03-29 01:30"),
        ("Europe/Dublin", "2026-03-29 02:00", "2026-03-29 01:00"),
        ("Europe/Dublin", "2026-10-25 01:30", "2026-10-25 01:30"),
        ("America/New_York", "2026-03-08 02:30", "2026-03-08 07:30"),
        ("America/New_York", "2026-03-08 03:00", "2026-03-08 07:00"),
        ("America/New_York", "2026-11-01 01:00", "2026-11-01 06:00"),
        ("America/New_York", "2026-11-01 02:00", "2026-11-01 07:00"),
        ("America/St_Johns", "2026-03-08 02:15", "2026-03-08 05:45"),
        ("America/St_Johns", "2026-07-01 08:00", "2026-07-01 10:30"),
        ("America/St_Johns", "2026-11-01 01:55", "2026-11-01 05:25"),
        ("America/St_Johns", "2026-11-01 02:00", "2026-11-01 05:30"),
        (
            "Australia/Lord_Howe",
            "2026-04-05 01:45",
            "2026-04-04 15:15",
        ),
        (
            "Australia/Lord_Howe",
            "2026-04-05 02:00",
            "2026-04-04 15:30",
        ),
        (
            "Australia/Lord_Howe",
            "2026-10-04 02:15",
            "2026-10-03 15:45",
        ),
        (
            "Australia/Lord_Howe",
            "2026-10-04 02:30",
            "2026-10-03 15:30",
        ),
        ("America/Santiago", "2026-04-04 23:30", "2026-04-05 03:30"),
        ("America/Santiago", "2026-04-05 00:00", "2026-04-05 04:00"),
        ("America/Santiago", "2026-09-06 00:00", "2026-09-06 04:00"),
        ("America/Santiago", "2026-09-06 00:30", "2026-09-06 04:30"),
        ("Asia/Kathmandu", "2026-01-01 00:00", "2025-12-31 18:15"),
        ("Asia/Kathmandu", "2026-07-01 00:00", "2026-06-30 18:15"),
        ("Asia/Kathmandu", "2000-01-01 00:00", "1999-12-31 18:15"),
        ("Asia/Kathmandu", "2100-12-31 23:55", "2100-12-31 18:10"),
        ("Pacific/Kiritimati", "2026-01-01 00:00", "2025-12-31 10:00"),
        ("Pacific/Kiritimati", "2026-07-01 13:55", "2026-06-30 23:55"),
        ("Pacific/Kiritimati", "2000-01-01 00:00", "1999-12-31 10:00"),
        ("Pacific/Kiritimati", "2100-12-31 23:55", "2100-12-31 09:55"),
        ("Pacific/Pago_Pago", "2026-01-01 00:00", "2026-01-01 11:00"),
        ("Pacific/Pago_Pago", "2026-07-01 13:00", "2026-07-02 00:00"),
        ("Pacific/Pago_Pago", "2000-01-01 00:00", "2000-01-01 11:00"),
        ("Pacific/Pago_Pago", "2100-12-31 23:55", "2101-01-01 10:55"),
        ("Europe/Stockholm", "2050-07-01 12:00", "2050-07-01 10:00"),
        ("Europe/Stockholm", "2050-12-01 12:00", "2050-12-01 11:00"),
        ("Europe/Stockholm", "2100-07-01 12:00", "2100-07-01 10:00"),
        ("Europe/Stockholm", "2100-12-01 12:00", "2100-12-01 11:00"),
    ] {
        let (day, time) = local.split_once(' ').unwrap();
        let (hour, minute) = time.split_once(':').unwrap();
        let time = RemindAt {
            hour: hour.parse().unwrap(),
            minute: minute.parse().unwrap(),
        };
        let day = parse_date(day).unwrap().unwrap();
        let at = Zone::named(zone).unwrap().moment(day, time);
        let expected = format!("{}:00Z", expected.replace(' ', "T"));
        let expected: Timestamp = expected.parse().unwrap();
        assert_eq!(at, expected.as_microsecond(), "{zone} {local}");
    }
}

/// A time that the clocks skip is an hour later, and of one that comes twice it is the second.
#[test]
fn moments_when_the_clocks_change_are_the_later_ones() {
    let zone = Zone::named("Europe/Stockholm").unwrap();
    for (day, hour, expected) in [
        ("2026-03-28", 2, "2026-03-28T01:30:00Z"),
        ("2026-03-29", 2, "2026-03-29T01:30:00Z"),
        ("2026-03-29", 3, "2026-03-29T01:30:00Z"),
        ("2026-10-25", 2, "2026-10-25T01:30:00Z"),
        ("2026-10-25", 3, "2026-10-25T02:30:00Z"),
    ] {
        let time = RemindAt { hour, minute: 30 };
        let at = zone.moment(parse_date(day).unwrap().unwrap(), time);
        let expected: Timestamp = expected.parse().unwrap();
        assert_eq!(at, expected.as_microsecond(), "{day} {hour}:30");
    }
}

/// The zones that are called like abbreviations have summer time.
#[test]
fn zones_called_like_abbreviations_have_summer_time() {
    // 2026-07-01 21:30 UTC.
    let at = 1_782_941_400 * SECOND;
    let day = |name| Zone::named(name).unwrap().day(at).to_string();
    let days = ["CET", "MET", "EET", "WET"].map(day);
    assert_eq!(
        days,
        ["2026-07-01", "2026-07-01", "2026-07-02", "2026-07-01"]
    );
    let day = |name| {
        Zone::named(name)
            .unwrap()
            .day(at + 45 * 60 * SECOND)
            .to_string()
    };
    let days = ["CET", "MET", "EET", "WET"].map(day);
    assert_eq!(
        days,
        ["2026-07-02", "2026-07-02", "2026-07-02", "2026-07-01"]
    );
}

/// Only the exact name of a zone is accepted; anything else is UTC.
#[test]
fn only_exact_names_are_zones() {
    for name in [
        "UTC",
        "Etc/UTC",
        "Europe/Stockholm",
        "Asia/Calcutta",
        "Asia/Kolkata",
    ] {
        assert_eq!(Zone::named(name).expect(name).name(), name);
        assert_eq!(Zone::or_utc(Some(name)).name(), name);
    }
    let padded = format!("{:64}", "Europe/Stockholm");
    let long = "Europe/Stockholm".repeat(5);
    for name in [
        "",
        "utc",
        "europe/stockholm",
        "EUROPE/STOCKHOLM",
        "Europe/Stockholm ",
        " Europe/Stockholm",
        "Europe/stockholm",
        "Europe/Nowhere",
        "Etc/Unknown",
        "etc/unknown",
        "CET-1CEST",
        "+01:00",
        "../etc/passwd",
        "Europe/Stockholm\0",
        "Europe/Malmö",
        &padded,
        &long,
    ] {
        assert!(Zone::named(name).is_none(), "{name:?}");
        assert_eq!(Zone::or_utc(Some(name)).name(), "UTC");
    }
    assert_eq!(Zone::or_utc(None).name(), "UTC");
}

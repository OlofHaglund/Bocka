//! Time zones: the copy in the program must give the same days as Postgres, and only exact
//! names count.

use std::collections::{BTreeMap, BTreeSet};

use jiff::{
    Timestamp, ToSpan,
    civil::{Date, Time, date, time},
    tz::{AmbiguousOffset, TimeZone, TimeZoneDatabase},
};
use sqlx::PgPool;

use super::super::{
    super::validation::{RemindAt, parse_date},
    Calendar,
    zone::Zone,
};
use crate::clock::SECOND;

/// How many zones may differ. The two copies are rarely of the same release, and each
/// release changes a few zones (with their other names); a mistake of ours changes hundreds.
/// More than this means that `jiff` or the Postgres image is years old.
const MAX_DIFFERENT: usize = 40;

/// Names that Postgres reads as abbreviations: a fixed distance from UTC, without the summer
/// time these zones have.
const ABBREVIATIONS: [&str; 4] = ["CET", "EET", "MET", "WET"];

/// The last second of a day and the first of the next must be on the same days for both, in
/// every zone both know, twice a year from 1990 to 2037. Prints what differs.
#[sqlx::test]
async fn days_are_the_same_as_in_postgres(pool: PgPool) {
    let rows: Vec<(String, i64, String, String)> = sqlx::query_as(
        "WITH midnights AS (
             SELECT n.name, extract(epoch FROM d AT TIME ZONE n.name)::bigint AS at
               FROM pg_timezone_names n,
                    generate_series(timestamp '1990-01-10', '2037-12-31', interval '181 days') d)
         SELECT name, at, (to_timestamp(at - 1) AT TIME ZONE name)::date::text,
                (to_timestamp(at) AT TIME ZONE name)::date::text
           FROM midnights",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let (mut compared, mut only_postgres) = (BTreeSet::new(), BTreeSet::new());
    let mut different: BTreeMap<&str, String> = BTreeMap::new();
    for (name, at, before, after) in &rows {
        let Some(zone) = Zone::named(name) else {
            only_postgres.insert(name.as_str());
            continue;
        };
        assert_eq!(zone.name(), name);
        compared.insert(name.as_str());
        let days = [at - 1, *at].map(|at| zone.day(at * SECOND).to_string());
        if days != [before.clone(), after.clone()] && !ABBREVIATIONS.contains(&name.as_str()) {
            different.insert(name, format!("{at}: {before} {after}, not {days:?}"));
        }
    }
    let ours: BTreeSet<String> = TimeZoneDatabase::bundled()
        .available()
        .map(|name| name.to_string())
        .collect();
    let only_ours: Vec<&String> = ours
        .iter()
        .filter(|name| !rows.iter().any(|row| row.0 == **name))
        .collect();
    println!("compared: {}", compared.len());
    println!("only Postgres: {only_postgres:?}\nonly ours: {only_ours:?}");
    println!("different: {different:#?}");
    assert!(compared.len() > 500, "{}", compared.len());
    assert!(different.len() <= MAX_DIFFERENT, "{different:#?}");
}

/// The local times to compare in a zone, as (day, time): on ordinary days, and every quarter
/// of an hour around each change of its clocks from 2020 to 2030.
fn local_times(zone: &TimeZone) -> BTreeSet<(Date, Time)> {
    let mut out = BTreeSet::new();
    for month in 1..=12 {
        for (hour, minute) in [(0, 0), (8, 5), (23, 55)] {
            out.insert((date(2026, month, 13), time(hour, minute, 0, 0)));
        }
    }
    let start: Timestamp = "2020-01-01T00:00:00Z".parse().unwrap();
    for change in zone.following(start) {
        let after = zone.to_datetime(change.timestamp());
        if after.year() > 2030 {
            break;
        }
        for quarter in -12..=12 {
            let at = after.saturating_add((15 * quarter).minutes());
            // Reminders are at every fifth minute; some old changes were not.
            let minute = at.minute() / 5 * 5;
            out.insert((at.date(), time(at.hour(), minute, 0, 0)));
        }
    }
    out
}

/// A reminder's day and time are the same moment as in Postgres, in every zone both know:
/// also when the clocks skip the time, or it comes twice.
#[sqlx::test]
async fn moments_are_the_same_as_in_postgres(pool: PgPool) {
    let known: Vec<String> = sqlx::query_scalar("SELECT name FROM pg_timezone_names")
        .fetch_all(&pool)
        .await
        .unwrap();
    let (mut names, mut texts, mut ours) = (Vec::new(), Vec::new(), Vec::new());
    let (mut skipped, mut twice) = (0, 0);
    for name in &known {
        let Some(zone) = Zone::named(name) else {
            continue;
        };
        let rules = TimeZoneDatabase::bundled().get(name).unwrap();
        for (day, time) in local_times(&rules) {
            let local = day.to_datetime(time);
            match rules.to_ambiguous_timestamp(local).offset() {
                AmbiguousOffset::Gap { .. } => skipped += 1,
                AmbiguousOffset::Fold { .. } => twice += 1,
                AmbiguousOffset::Unambiguous { .. } => {}
            }
            let day = parse_date(&day.to_string()).unwrap().unwrap();
            let remind_at = RemindAt {
                hour: time.hour() as u32,
                minute: time.minute() as u32,
            };
            names.push(name.as_str());
            texts.push(local.to_string());
            ours.push(zone.moment(day, remind_at));
        }
    }
    assert!(names.len() > 50_000 && skipped > 5_000 && twice > 5_000);
    let sql: Vec<i64> = sqlx::query_scalar(
        "SELECT (extract(epoch FROM l.at::timestamp AT TIME ZONE l.name) * 1000000)::bigint
           FROM unnest($1::text[], $2::text[]) WITH ORDINALITY AS l(name, at, n) ORDER BY l.n",
    )
    .bind(&names)
    .bind(&texts)
    .fetch_all(&pool)
    .await
    .unwrap();
    let mut different: BTreeMap<&str, String> = BTreeMap::new();
    for (((name, text), ours), sql) in names.iter().zip(&texts).zip(&ours).zip(&sql) {
        if ours != sql && !ABBREVIATIONS.contains(name) {
            different.insert(name, format!("{text}: {sql}, not {ours}"));
        }
    }
    println!(
        "compared: {} ({skipped} skipped, {twice} twice)",
        names.len()
    );
    println!("different: {different:#?}");
    assert!(different.len() <= MAX_DIFFERENT, "{different:#?}");
    for name in [
        "UTC",
        "Europe/Stockholm",
        "Europe/Dublin",
        "Australia/Lord_Howe",
    ] {
        assert!(!different.contains_key(name), "{different:#?}");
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

/// The zones that Postgres reads as abbreviations have summer time.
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

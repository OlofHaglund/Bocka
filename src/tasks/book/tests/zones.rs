//! Time zones: the copy in the program must give the same days as Postgres, and only exact
//! names count.

use std::collections::{BTreeMap, BTreeSet};

use jiff::tz::TimeZoneDatabase;
use sqlx::PgPool;

use super::super::{Calendar, zone::Zone};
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
